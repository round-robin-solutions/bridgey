using System.Text.Json;
using System.Text.Json.Nodes;

namespace Bridgey.Accounts;

/// <summary>What bringing the locked box and this PC together came to.</summary>
public enum BoxState
{
    /// <summary>Both have the same, or there was nothing to do.</summary>
    Fine,
    /// <summary>The service had a box before and has none now. Only the person decides to make it again.</summary>
    Gone,
    /// <summary>The account's box belongs to another list of devices.</summary>
    OtherList,
    /// <summary>The service lacks what it had before.</summary>
    WentBack,
}

/// <summary>
/// Carries the locked box between bridgey_core and the service, one job at a time. bridgey_core merges, decides and
/// signs; this only moves bytes and answers 412 by reading again.
/// </summary>
public sealed class AccountBox(Func<JsonObject, JsonObject> core, AccountService service)
{
    private readonly SemaphoreSlim _one = new(1, 1);
    private string? _revision;

    /// <summary>Reads the box when it changed, and writes ours when bridgey_core says the box lacks something.</summary>
    /// <param name="keyUnsaved">The recovery key is not saved yet: the first box waits for it.</param>
    public async Task<BoxState> CheckAsync(bool write, bool keyUnsaved)
    {
        await _one.WaitAsync();
        try
        {
            var state = BoxState.Fine;
            for (var tries = 0; tries < 4; tries++)
            {
                var (box, same) = await service.BoxAsync(_revision);
                if (box is not null)
                {
                    var read = core(new JsonObject { ["op"] = "box.read", ["box"] = box.Box, ["revision"] = box.Revision });
                    if (!Is(read, "ok")) return AccountService.Text(read["error"]) == "other_list" ? BoxState.OtherList : throw new AccountException(AccountService.Text(read["error"]) ?? "invalid");
                    _revision = box.Revision;
                    if (Is(read, "rolledBack")) state = BoxState.WentBack;
                    write |= Is(read, "write");
                }
                if (!write) return state;
                var made = core(new JsonObject { ["op"] = "box.write" });
                if (!Is(made, "ok") || made["write"] is not JsonObject w) return state;
                var body = AccountService.Text(w["body"]) ?? "";
                // Our box names an earlier one, and there is none: it was deleted. Never made again without asking.
                if (box is null && !same && !First(body)) return BoxState.Gone;
                if (keyUnsaved && First(body)) return state;
                var (result, revision) = await service.WriteBoxAsync(body, AccountService.Text(w["writer"]) ?? "", AccountService.Text(w["signature"]) ?? "");
                if (result == BoxWrite.Written)
                {
                    Wrote(revision!);
                    return state;
                }
                // Removed elsewhere, or somebody wrote first: read what there is now.
                _revision = null;
                write = result == BoxWrite.Changed;
            }
            throw new AccountException("unavailable");
        }
        finally { _one.Release(); }
    }

    /// <summary>The box a restore made, already signed. A refusal leaves everything as it was.</summary>
    public async Task<BoxWrite> PutAsync(JsonObject write)
    {
        await _one.WaitAsync();
        try
        {
            var (result, revision) = await service.WriteBoxAsync(AccountService.Text(write["body"]) ?? "", AccountService.Text(write["writer"]) ?? "", AccountService.Text(write["signature"]) ?? "");
            if (result == BoxWrite.Written) Wrote(revision!);
            return result;
        }
        finally { _one.Release(); }
    }

    private void Wrote(string revision)
    {
        _revision = revision;
        core(new JsonObject { ["op"] = "box.wrote", ["revision"] = revision });
    }

    /// <summary>Another account, or signed out: what was read before says nothing any more.</summary>
    public void Reset() => _revision = null;

    internal static bool First(string body)
    {
        try { return JsonNode.Parse(body) is JsonObject o && o.ContainsKey("previous") && o["previous"] is null; }
        catch (JsonException) { return false; }
    }

    internal static bool Is(JsonNode? node, string key) => node?[key] is JsonValue v && v.TryGetValue<bool>(out var on) && on;
}
