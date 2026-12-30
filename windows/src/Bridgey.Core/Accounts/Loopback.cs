using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;

namespace Bridgey.Accounts;

/// <summary>
/// Where the browser returns after Continue with Google: this PC's own loopback address on a free port, for one
/// answer. Anything else that connects gets 404 and changes nothing.
/// </summary>
internal sealed class Loopback : IDisposable
{
    public const string Path = "/oauth/callback";
    private const int MaxHead = 16 * 1024;
    private readonly TcpListener _listener = new(IPAddress.Loopback, 0) { ExclusiveAddressUse = true };

    public Loopback()
    {
        _listener.Start();
        Redirect = $"http://127.0.0.1:{((IPEndPoint)_listener.LocalEndpoint).Port}{Path}";
    }

    public string Redirect { get; }

    /// <summary>The authorisation code. Throws <see cref="AccountException"/> for a refusal or an answer that is not ours.</summary>
    public async Task<string> WaitAsync(string state, string issuer, CancellationToken cancel)
    {
        while (true)
        {
            using var client = await _listener.AcceptTcpClientAsync(cancel).ConfigureAwait(false);
            var query = Query(await FirstLineAsync(client, cancel).ConfigureAwait(false));
            if (query is null)
            {
                await AnswerAsync(client, "404 Not Found", "Not found.", cancel).ConfigureAwait(false);
                continue;
            }
            // One answer and no more, whatever it says.
            _listener.Stop();
            await AnswerAsync(client, "200 OK", "You can go back to Bridgey.", cancel).ConfigureAwait(false);
            return Code(query, state, issuer);
        }
    }

    /// <summary>The query of a request for the return address, or null for any other request.</summary>
    internal static string? Query(string? line)
    {
        var parts = line?.Split(' ');
        if (parts is not ["GET", var target, "HTTP/1.1" or "HTTP/1.0"]) return null;
        return target.StartsWith(Path + "?", StringComparison.Ordinal) ? target[(Path.Length + 1)..] : null;
    }

    internal static string Code(string query, string state, string issuer)
    {
        var values = new Dictionary<string, string>();
        foreach (var pair in query.Split('&', StringSplitOptions.RemoveEmptyEntries))
        {
            var at = pair.IndexOf('=');
            var key = Decode(at < 0 ? pair : pair[..at]);
            // A value given twice could be read two ways.
            if (!values.TryAdd(key, at < 0 ? "" : Decode(pair[(at + 1)..]))) throw new AccountException("browser");
        }
        if (!values.TryGetValue("state", out var given) || !CryptographicOperations.FixedTimeEquals(Encoding.UTF8.GetBytes(given), Encoding.UTF8.GetBytes(state)))
            throw new AccountException("browser");
        if (!values.TryGetValue("iss", out var from) || from != issuer) throw new AccountException("browser");
        if (values.TryGetValue("error", out var error)) throw new AccountException(error == "access_denied" ? "browser_cancelled" : "browser");
        return values.TryGetValue("code", out var code) && code.Length > 0 ? code : throw new AccountException("browser");
    }

    private static string Decode(string text) => Uri.UnescapeDataString(text.Replace('+', ' '));

    private static async Task<string?> FirstLineAsync(TcpClient client, CancellationToken cancel)
    {
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(cancel);
        limit.CancelAfter(TimeSpan.FromSeconds(5));
        var buffer = new byte[MaxHead];
        var length = 0;
        try
        {
            // To the end of the head: a browser that is still sending would see its connection reset otherwise.
            while (length < buffer.Length)
            {
                var n = await client.GetStream().ReadAsync(buffer.AsMemory(length), limit.Token).ConfigureAwait(false);
                if (n == 0) break;
                length += n;
                if (buffer.AsSpan(0, length).IndexOf("\r\n\r\n"u8) >= 0) break;
            }
        }
        catch (OperationCanceledException) when (!cancel.IsCancellationRequested) { return null; }
        catch (IOException) { return null; }
        var end = buffer.AsSpan(0, length).IndexOf("\r\n"u8);
        return end < 0 ? null : Encoding.ASCII.GetString(buffer, 0, end);
    }

    private static async Task AnswerAsync(TcpClient client, string status, string text, CancellationToken cancel)
    {
        var body = Encoding.UTF8.GetBytes($"<!doctype html><meta charset=\"utf-8\"><title>Bridgey</title><p style=\"font:18px system-ui;margin:3em\">{text}</p>");
        var head = Encoding.ASCII.GetBytes($"HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {body.Length}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n");
        try
        {
            await client.GetStream().WriteAsync(head, cancel).ConfigureAwait(false);
            await client.GetStream().WriteAsync(body, cancel).ConfigureAwait(false);
        }
        catch (IOException) { }
    }

    public void Dispose() => _listener.Dispose();
}
