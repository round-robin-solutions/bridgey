using System.Buffers.Text;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Bridgey.Accounts;

/// <summary>
/// Why a call to an account service failed: `offline`, `signed_out`, `unavailable`, `browser`, `browser_cancelled`,
/// `no_browser`, or the service's own code.
/// </summary>
public sealed class AccountException(string code) : Exception(code)
{
    public string Code { get; } = code;
}

public sealed record SignInOptions(bool SignUp, bool Google, int MinPassword);

/// <summary>
/// The locked box as the service has it. Only bridgey_core reads what is inside, and it gets the whole answer: who may
/// write there is the service's word, which it compares with the list.
/// </summary>
/// <param name="PutBack">The signed call that puts it back first, for one that was deleted.</param>
public sealed record LockedBox(string Box, string Revision, JsonObject Answer, JsonObject? PutBack = null);

/// <summary>A call only listed devices may make: who signs, and the signature over its method, path and body.</summary>
public sealed record SignedCall(string Method, string Path, string Body, string Writer, string Signature);

public sealed record Approval(string Id, string State, string Offer, long ExpiresAt);

/// <summary>What a write of the box came to.</summary>
public enum BoxWrite
{
    Written,
    /// <summary>Someone wrote first: read, merge and write again.</summary>
    Changed,
    /// <summary>This PC was removed or was never listed, or the box goes by another recovery key. Not tried again.</summary>
    NotAWriter,
}

/// <summary>
/// The two services behind an account: sign-in, and the locked box with its approval requests. Neither decides which
/// devices trust each other; bridgey_core does. The refresh token is kept like the pairing data (DPAPI on Windows), the
/// access token only in memory, and nothing here writes a log.
/// </summary>
public sealed class AccountService
{
    public const string Client = "desktop";
    /// <summary>Signing in inside the app names the client with this; nothing listens there.</summary>
    public const string InAppRedirect = "http://127.0.0.1" + Loopback.Path;
    private const string Scopes = "openid email offline_access";
    private const string StoreKey = "signin";
    private const string Json = "application/json";
    /// <summary>After a deletion the service refuses tokens made before it for this long.</summary>
    private static readonly TimeSpan AfterDeletion = TimeSpan.FromSeconds(6);

    private readonly string _signIn;
    private readonly string _box;
    private readonly ISecretStore _store;
    private readonly HttpClient _http;
    private readonly SemaphoreSlim _refreshing = new(1, 1);
    private readonly object _gate = new();
    private JsonObject? _kept;
    private bool _loaded;
    private string? _access;
    private DateTime _accessUntil;

    public AccountService(string signInUrl, string boxUrl, ISecretStore store, HttpMessageHandler? handler = null)
    {
        _signIn = Base(signInUrl);
        _box = Base(boxUrl);
        _store = store;
        // No redirects: a password or token goes to the address in the edition file or nowhere.
        _http = new HttpClient(handler ?? new SocketsHttpHandler { AllowAutoRedirect = false, UseCookies = false })
        {
            Timeout = TimeSpan.FromSeconds(20),
            MaxResponseContentBufferSize = 8 * 1024 * 1024,
        };
        _http.DefaultRequestHeaders.UserAgent.ParseAdd($"BridgeyRR-Windows/{Edition.VersionName}");
    }

    private static string Base(string url) => Uri.TryCreate(url, UriKind.Absolute, out var uri) && uri.Scheme == Uri.UriSchemeHttps ? url.TrimEnd('/') : "";

    /// <summary>False while the edition names no services: Google and email are hidden.</summary>
    public bool Available => _signIn.Length > 0 && _box.Length > 0;
    public bool SignedIn => Available && Kept is not null;
    public string Email => Text(Kept?["email"]) ?? "";
    /// <summary>Signed in through the browser, so this app may have no password to ask for.</summary>
    public bool ByBrowser => Kept?["browser"] is JsonValue v && v.TryGetValue<bool>(out var on) && on;
    public string Issuer => _signIn + "/api/auth";
    public string DeletePage => _signIn + "/delete-account";

    /// <summary>
    /// Signs a call for listed devices (bridgey_core's box.call): method, path, body. Null while this PC is on no list; the
    /// service then refuses the call.
    /// </summary>
    public Func<string, string, string, SignedCall?>? Sign { get; set; }

    /// <summary>The service refused to renew the sign-in. Not raised when the person signs out.</summary>
    public event Action? Ended;

    // Signing in

    public async Task<SignInOptions> OptionsAsync(CancellationToken cancel = default)
    {
        var body = Expect(await RequestAsync(new HttpRequestMessage(HttpMethod.Get, $"{_signIn}/native/v1/config?client_id={Client}"), cancel).ConfigureAwait(false));
        bool On(string key) => body?[key] is JsonValue v && v.TryGetValue<bool>(out var on) && on;
        var min = body?["password"]?["min_length"] is JsonValue m && m.TryGetValue<int>(out var n) ? n : 1;
        return new SignInOptions(On("sign_up"), On("google"), min);
    }

    /// <summary>Emails a six-digit code. The answer is the same whether or not the address has an account.</summary>
    public Task SignUpAsync(string email, CancellationToken cancel = default) => EmailAsync("sign-up", email, cancel);

    /// <summary>Emails a link to choose a new password.</summary>
    public Task ResetPasswordAsync(string email, CancellationToken cancel = default) => EmailAsync("password-reset", email, cancel);

    private async Task EmailAsync(string what, string email, CancellationToken cancel) =>
        Expect(await RequestAsync(Post($"{_signIn}/native/v1/{what}", new JsonObject { ["client_id"] = Client, ["email"] = email }), cancel).ConfigureAwait(false));

    public Task PasswordAsync(string email, string password, CancellationToken cancel = default) =>
        InAppAsync(new JsonObject { ["type"] = "password", ["email"] = email, ["password"] = password }, cancel);

    /// <summary>Finishes making an account with the emailed code.</summary>
    public Task EmailCodeAsync(string email, string code, string password, CancellationToken cancel = default) =>
        InAppAsync(new JsonObject { ["type"] = "email_code", ["email"] = email, ["code"] = code, ["password"] = password }, cancel);

    private async Task InAppAsync(JsonObject credential, CancellationToken cancel)
    {
        var (verifier, challenge) = Pkce();
        var state = Secret();
        var answer = Expect(await RequestAsync(Post($"{_signIn}/native/v1/authorize", new JsonObject
        {
            ["client_id"] = Client, ["redirect_uri"] = InAppRedirect, ["scope"] = Scopes, ["resource"] = _box,
            ["code_challenge"] = challenge, ["code_challenge_method"] = "S256", ["state"] = state, ["credential"] = credential,
        }), cancel).ConfigureAwait(false));
        if (Text(answer?["authorization_code"]) is not { } code || Text(answer?["state"]) != state || Text(answer?["iss"]) != Issuer) throw new AccountException("unavailable");
        await RedeemAsync(code, verifier, InAppRedirect, byBrowser: false, cancel).ConfigureAwait(false);
    }

    /// <summary>Continue with Google: the system browser, back to a loopback address with PKCE.</summary>
    public async Task BrowserAsync(Func<string, bool> open, CancellationToken cancel)
    {
        using var loopback = new Loopback();
        var (verifier, challenge) = Pkce();
        var state = Secret();
        var url = $"{Issuer}/oauth2/authorize?" + string.Join('&', new (string Key, string Value)[]
        {
            ("response_type", "code"), ("client_id", Client), ("redirect_uri", loopback.Redirect), ("scope", Scopes), ("resource", _box),
            ("code_challenge", challenge), ("code_challenge_method", "S256"), ("state", state),
        }.Select(p => $"{p.Key}={Uri.EscapeDataString(p.Value)}"));
        if (!open(url)) throw new AccountException("no_browser");
        var code = await loopback.WaitAsync(state, Issuer, cancel).ConfigureAwait(false);
        await RedeemAsync(code, verifier, loopback.Redirect, byBrowser: true, cancel).ConfigureAwait(false);
    }

    private async Task RedeemAsync(string code, string verifier, string redirect, bool byBrowser, CancellationToken cancel)
    {
        var answer = Expect(await RequestAsync(Form("/oauth2/token", ("grant_type", "authorization_code"), ("code", code), ("code_verifier", verifier),
            ("redirect_uri", redirect), ("client_id", Client), ("resource", _box)), cancel).ConfigureAwait(false));
        var id = Text(answer?["id_token"]);
        var record = new JsonObject { ["email"] = ClaimIn(id, "email"), ["person"] = ClaimIn(id, "sub"), ["browser"] = byBrowser };
        // Nothing else touches the sign-in while one takes the place of another.
        await _refreshing.WaitAsync(CancellationToken.None).ConfigureAwait(false);
        JsonObject? before;
        try
        {
            before = Kept;
            if (before is not null && Text(before["person"]) != Text(record["person"]))
            {
                // Asked to sign in again, and somebody else did: this PC stays with the account it has.
                await RevokeAsync(Text(answer?["refresh_token"])).ConfigureAwait(false);
                throw new AccountException("other_person");
            }
            Take(answer, record);
        }
        finally { _refreshing.Release(); }
        // The new one is saved; the one it replaces would stay until it runs out.
        if (before is not null) await RevokeAsync(Text(before["refresh"])).ConfigureAwait(false);
    }

    /// <summary>Ends one sign-in at the service, when it can be reached.</summary>
    private async Task RevokeAsync(string? refresh)
    {
        if (refresh is null) return;
        try { await RequestAsync(Form("/oauth2/revoke", ("token", refresh), ("token_type_hint", "refresh_token"), ("client_id", Client)), default).ConfigureAwait(false); }
        catch (AccountException) { }
    }

    /// <summary>Keeps the new refresh token before anything uses the access token that came with it.</summary>
    /// <param name="of">The sign-in it renews, which has to be the one still there.</param>
    private string Take(JsonNode? answer, JsonObject record, JsonObject? of = null)
    {
        if (Text(answer?["access_token"]) is not { } access) throw new AccountException("unavailable");
        if (Text(answer?["refresh_token"]) is { } refresh) record["refresh"] = refresh;
        if (Text(answer?["id_token"]) is { } id) record["id"] = id;
        if (record["refresh"] is null) throw new AccountException("unavailable");
        Keep(record, of);
        var seconds = answer?["expires_in"] is JsonValue v && v.TryGetValue<int>(out var s) ? s : 60;
        lock (_gate)
        {
            _access = access;
            _accessUntil = DateTime.UtcNow.AddSeconds(Math.Max(0, seconds - 30));
        }
        return access;
    }

    /// <summary>The address (for the screen) or the person in the ID token, which came straight from the token endpoint over TLS.</summary>
    internal static string ClaimIn(string? idToken, string claim)
    {
        try
        {
            var part = idToken?.Split('.') is [_, var claims, _] ? claims : "";
            return Text(JsonNode.Parse(Base64Url.DecodeFromChars(part))?[claim]) ?? "";
        }
        catch (Exception e) when (e is JsonException or FormatException) { return ""; }
    }

    /// <param name="refused">The access token the service just refused, so that two calls at once renew it once.</param>
    private async Task<string> AccessAsync(string? refused, CancellationToken cancel)
    {
        await _refreshing.WaitAsync(cancel).ConfigureAwait(false);
        try
        {
            if (Kept is not { } kept || Text(kept["refresh"]) is not { } refresh) throw new AccountException("signed_out");
            lock (_gate)
            {
                if (_access is { } access && access != refused && DateTime.UtcNow < _accessUntil) return access;
            }
            var reply = await RequestAsync(Form("/oauth2/token", ("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", Client), ("resource", _box)), cancel).ConfigureAwait(false);
            // Signed out meanwhile, or signed in anew: this answer belongs to a sign-in that is over, and saving it would look
            // like a stolen token to the service.
            if (!ReferenceEquals(Kept, kept)) throw new AccountException("signed_out");
            if (Text(reply.Body?["error"]) == "invalid_grant")
            {
                Forget();
                Ended?.Invoke();
                throw new AccountException("signed_out");
            }
            return Take(Expect(reply), (JsonObject)kept.DeepClone(), kept);
        }
        finally { _refreshing.Release(); }
    }

    /// <summary>Ends this sign-in at the service when it can be reached, and here in any case.</summary>
    public async Task SignOutAsync()
    {
        var kept = Kept;
        Forget();
        if (kept is not null && Available) await RevokeAsync(Text(kept["refresh"])).ConfigureAwait(false);
    }

    /// <summary>
    /// Ends every sign-in but this one. Without a password only within ten minutes of signing in, else `sign_in_again`.
    /// </summary>
    public async Task SignOutOthersAsync(CancellationToken cancel = default) =>
        Expect(await AuthorisedAsync(() => Post($"{_signIn}/native/v1/sign-out", new JsonObject { ["client_id"] = Client, ["keep_this"] = true }), cancel).ConfigureAwait(false));

    /// <summary>Deletes the account and, through the sign-in service, the box.</summary>
    public async Task DeleteAsync(string password, CancellationToken cancel = default)
    {
        Expect(await AuthorisedAsync(() => Post($"{_signIn}/native/v1/account/delete",
            new JsonObject { ["client_id"] = Client, ["credential"] = new JsonObject { ["type"] = "password", ["password"] = password } }), cancel).ConfigureAwait(false));
        Forget();
    }

    /// <summary>What both services hold about the person, for Save a copy.</summary>
    public async Task<JsonObject> ExportAsync(CancellationToken cancel = default)
    {
        var signIn = Expect(await AuthorisedAsync(() => new HttpRequestMessage(HttpMethod.Get, $"{_signIn}/native/v1/account/export?client_id={Client}"), cancel).ConfigureAwait(false));
        var box = Expect(await AuthorisedAsync(() => Get("/v1/export"), cancel).ConfigureAwait(false));
        return new JsonObject { ["signIn"] = signIn?.DeepClone(), ["box"] = box?.DeepClone() };
    }

    // The box

    /// <summary>The box; null when there is none. <paramref name="known"/> is a revision already read: <c>Same</c> when it has not changed.</summary>
    public async Task<(LockedBox? Box, bool Same)> BoxAsync(string? known, CancellationToken cancel = default)
    {
        var reply = await AuthorisedAsync(() =>
        {
            var request = Get("/v1/box");
            if (known is not null) request.Headers.TryAddWithoutValidation("If-None-Match", $"\"{known}\"");
            return request;
        }, cancel).ConfigureAwait(false);
        if (reply.Status == 304) return (null, true);
        if (reply.Status == 404) return (null, false);
        return (Locked(Expect(reply)), false);
    }

    internal static LockedBox Locked(JsonNode? body) => body is JsonObject answer && Text(answer["box"]) is { } box && Text(answer["revision"]) is { } revision ? new LockedBox(box, revision, answer) : throw new AccountException("unavailable");

    /// <summary>Sends what bridgey_core signed, byte for byte.</summary>
    public async Task<(BoxWrite Result, string? Revision)> WriteBoxAsync(string body, string writer, string signature, CancellationToken cancel = default)
    {
        var reply = await AuthorisedAsync(() => Signed(new SignedCall("PUT", "/v1/box", body, writer, signature)), cancel).ConfigureAwait(false);
        if (reply.Status == 412) return (BoxWrite.Changed, null);
        if (reply.Status == 403 && Text(reply.Body?["error"]) is "not_a_writer" or "recovery_key_only") return (BoxWrite.NotAWriter, null);
        return (BoxWrite.Written, Text(Expect(reply)?["revision"]) ?? throw new AccountException("unavailable"));
    }

    /// <summary>The boxes somebody deleted that the service still has, as it answers.</summary>
    public async Task<JsonArray> DeletedAsync(CancellationToken cancel = default) =>
        Expect(await AuthorisedAsync(() => Get("/v1/box/deleted"), cancel).ConfigureAwait(false))?["boxes"] is JsonArray boxes ? (JsonArray)boxes.DeepClone() : [];

    /// <summary>
    /// Deletes the box of a list that this PC has left behind; the sign-in stays. Signed by a listed device, or without
    /// <paramref name="call"/> only within ten minutes of signing in (`sign_in_again`). Only after the person said so.
    /// </summary>
    public async Task DeleteBoxAsync(SignedCall? call, CancellationToken cancel = default)
    {
        Expect(await AuthorisedAsync(() => call is null ? new HttpRequestMessage(HttpMethod.Delete, _box + "/v1/account") : Signed(call), cancel).ConfigureAwait(false));
        await Task.Delay(AfterDeletion, cancel).ConfigureAwait(false);
        string? old;
        lock (_gate) old = _access;
        await AccessAsync(old, cancel).ConfigureAwait(false);
    }

    /// <summary>Sends a call bridgey_core signed, as it is.</summary>
    public async Task SendAsync(SignedCall call, CancellationToken cancel = default) =>
        Expect(await AuthorisedAsync(() => Signed(call), cancel).ConfigureAwait(false));

    // Approval requests

    public async Task<Approval> AskAsync(string offer, CancellationToken cancel = default)
    {
        var body = Expect(await AuthorisedAsync(() => Post(_box + "/v1/approvals", new JsonObject { ["offer"] = offer }), cancel).ConfigureAwait(false));
        return new Approval(Text(body?["id"]) ?? throw new AccountException("unavailable"), "waiting", offer, Long(body?["expiresAt"]));
    }

    public async Task<IReadOnlyList<Approval>> ApprovalsAsync(CancellationToken cancel = default) =>
        Expect(await AuthorisedAsync(() => Listed(HttpMethod.Get, "/v1/approvals"), cancel).ConfigureAwait(false))?["approvals"] is JsonArray list
            ? [.. list.Select(Read).OfType<Approval>()] : [];

    /// <summary>Null once the request is gone: expired or cancelled.</summary>
    public async Task<Approval?> ApprovalAsync(string id, CancellationToken cancel = default)
    {
        var reply = await AuthorisedAsync(() => Get($"/v1/approvals/{Uri.EscapeDataString(id)}"), cancel).ConfigureAwait(false);
        return reply.Status == 404 ? null : Read(Expect(reply));
    }

    private static Approval? Read(JsonNode? a) => Text(a?["id"]) is { } id && Text(a?["state"]) is { } state ? new Approval(id, state, Text(a?["offer"]) ?? "", Long(a?["expiresAt"])) : null;

    /// <summary>Lets the asking device know that this one is on its way. It adds nobody.</summary>
    public async Task AnswerAsync(string id, CancellationToken cancel = default) =>
        Expect(await AuthorisedAsync(() => Listed(HttpMethod.Post, $"/v1/approvals/{Uri.EscapeDataString(id)}/answer", new JsonObject { ["reply"] = Base64Url.EncodeToString("{\"v\":1}"u8) }), cancel).ConfigureAwait(false));

    /// <summary>Not me: the service refuses new requests for a day.</summary>
    public async Task DeclineAsync(string id, CancellationToken cancel = default) =>
        Expect(await AuthorisedAsync(() => Listed(HttpMethod.Post, $"/v1/approvals/{Uri.EscapeDataString(id)}/decline"), cancel).ConfigureAwait(false));

    public async Task WithdrawAsync(string id, CancellationToken cancel = default) =>
        Expect(await AuthorisedAsync(() => new HttpRequestMessage(HttpMethod.Delete, $"{_box}/v1/approvals/{Uri.EscapeDataString(id)}"), cancel).ConfigureAwait(false));

    // Requests

    private readonly record struct Reply(int Status, JsonNode? Body);

    private HttpRequestMessage Get(string path) => new(HttpMethod.Get, _box + path);

    /// <summary>A call for listed devices, signed for this very method, path and body.</summary>
    private HttpRequestMessage Listed(HttpMethod method, string path, JsonObject? body = null)
    {
        var text = body?.ToJsonString() ?? "";
        return Signed(Sign?.Invoke(method.Method, path, text) ?? throw new AccountException("not_a_writer"));
    }

    private HttpRequestMessage Signed(SignedCall call)
    {
        var request = new HttpRequestMessage(new HttpMethod(call.Method), _box + call.Path);
        if (call.Body.Length > 0)
        {
            request.Content = new ByteArrayContent(Encoding.UTF8.GetBytes(call.Body));
            request.Content.Headers.ContentType = new MediaTypeHeaderValue(Json);
        }
        request.Headers.TryAddWithoutValidation("Bridgey-Writer", call.Writer);
        request.Headers.TryAddWithoutValidation("Bridgey-Signature", call.Signature);
        return request;
    }

    private static HttpRequestMessage Post(string url, JsonObject body) => new(HttpMethod.Post, url) { Content = new StringContent(body.ToJsonString(), Encoding.UTF8, Json) };

    private HttpRequestMessage Form(string path, params (string Key, string Value)[] fields) =>
        new(HttpMethod.Post, Issuer + path) { Content = new FormUrlEncodedContent(fields.Select(f => KeyValuePair.Create(f.Key, f.Value))) };

    private async Task<Reply> RequestAsync(HttpRequestMessage request, CancellationToken cancel)
    {
        if (!Available) throw new AccountException("unavailable");
        using (request)
        {
            try
            {
                using var response = await _http.SendAsync(request, cancel).ConfigureAwait(false);
                var text = await response.Content.ReadAsStringAsync(cancel).ConfigureAwait(false);
                JsonNode? body = null;
                try { body = text.Length > 0 ? JsonNode.Parse(text) : null; }
                catch (JsonException) { }
                return new Reply((int)response.StatusCode, body as JsonObject);
            }
            catch (HttpRequestException) { throw new AccountException("offline"); }
            catch (OperationCanceledException) when (!cancel.IsCancellationRequested) { throw new AccountException("offline"); }
        }
    }

    /// <summary>With the access token: renewed once when it is refused, and once after a deletion elsewhere.</summary>
    private async Task<Reply> AuthorisedAsync(Func<HttpRequestMessage> make, CancellationToken cancel)
    {
        var token = await AccessAsync(null, cancel).ConfigureAwait(false);
        for (var tries = 0; ; tries++)
        {
            var request = make();
            request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", token);
            var reply = await RequestAsync(request, cancel).ConfigureAwait(false);
            if (reply.Status is not (401 or 410)) return reply;
            if (tries > 0)
            {
                if (reply.Status == 410) return reply;
                Forget();
                Ended?.Invoke();
                throw new AccountException("signed_out");
            }
            if (reply.Status == 410) await Task.Delay(AfterDeletion, cancel).ConfigureAwait(false);
            token = await AccessAsync(token, cancel).ConfigureAwait(false);
        }
    }

    private static JsonNode? Expect(Reply reply)
    {
        if (reply.Status is >= 200 and < 300) return reply.Body;
        var code = Text(reply.Body?["code"]) ?? Text(reply.Body?["error"]) ?? "unavailable";
        // The two services write this one differently.
        throw new AccountException(reply.Status >= 500 ? "unavailable" : code == "SIGN_IN_AGAIN" ? "sign_in_again" : code);
    }

    internal static string? Text(JsonNode? node) => node is JsonValue v && v.TryGetValue<string>(out var s) && s.Length > 0 ? s : null;

    private static long Long(JsonNode? node) => node is JsonValue v && v.TryGetValue<long>(out var n) ? n : 0;

    private static string Secret() => Base64Url.EncodeToString(RandomNumberGenerator.GetBytes(32));

    private static (string Verifier, string Challenge) Pkce()
    {
        var verifier = Secret();
        return (verifier, Base64Url.EncodeToString(SHA256.HashData(Encoding.ASCII.GetBytes(verifier))));
    }

    // What is kept

    private JsonObject? Kept
    {
        get
        {
            lock (_gate)
            {
                if (_loaded) return _kept;
                _loaded = true;
                try { _kept = _store.Load(StoreKey) is { } bytes ? JsonNode.Parse(bytes) as JsonObject : null; }
                catch (Exception e) when (e is JsonException or CryptographicException or IOException or UnauthorizedAccessException) { _kept = null; }
                return _kept;
            }
        }
    }

    private void Keep(JsonObject record, JsonObject? of)
    {
        lock (_gate)
        {
            if (of is not null && !ReferenceEquals(_kept, of)) throw new AccountException("signed_out");
            try { _store.Store(StoreKey, Encoding.UTF8.GetBytes(record.ToJsonString())); }
            catch (Exception e) when (e is CryptographicException or IOException or UnauthorizedAccessException) { throw new AccountException("storage"); }
            _kept = record;
            _loaded = true;
        }
    }

    private void Forget()
    {
        lock (_gate)
        {
            _kept = null;
            _loaded = true;
            _access = null;
            try { _store.Remove(StoreKey); }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
        }
    }
}
