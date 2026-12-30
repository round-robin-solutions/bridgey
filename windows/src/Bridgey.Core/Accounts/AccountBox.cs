using System.Text.Json.Nodes;

namespace Bridgey.Accounts;

/// <summary>What bringing the locked box and this PC together came to.</summary>
public enum BoxState
{
    /// <summary>Both have the same, or there was nothing to do.</summary>
    Fine,
    /// <summary>The box is gone, or is not this list's any more. bridgey_core says so with box_lost; nothing is written.</summary>
    Lost,
    /// <summary>The service lacks what it had before.</summary>
    WentBack,
    /// <summary>The box is of the list this PC left behind when it started again. <see cref="AccountBox.Replaces"/> takes it away.</summary>
    Earlier,
}

/// <summary>
/// Carries the locked box between bridgey_core and the service, one job at a time. bridgey_core merges, decides and
/// signs; this only moves bytes and answers 412 by reading again.
/// </summary>
public sealed class AccountBox(Func<JsonObject, JsonObject> core, AccountService service)
{
    private readonly SemaphoreSlim _one = new(1, 1);
    private string? _revision;

    /// <summary>With <see cref="BoxState.Earlier"/>: the signed call that deletes the earlier list's box.</summary>
    public JsonObject? Replaces { get; private set; }

    /// <summary>Reads the box when it changed, and writes ours when bridgey_core says the box lacks something.</summary>
    /// <param name="keyUnsaved">The recovery key is not saved yet: a box under it waits.</param>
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
                    var read = core(Read("box.read", box));
                    if (!Is(read, "ok"))
                    {
                        var error = AccountService.Text(read["error"]) ?? "invalid";
                        return error is "other_list" or "not_listed" or "cannot_open" ? BoxState.Lost : throw new AccountException(error);
                    }
                    if (Is(read, "earlier"))
                    {
                        Replaces = read["call"]?.DeepClone() as JsonObject;
                        return BoxState.Earlier;
                    }
                    _revision = box.Revision;
                    if (Is(read, "rolledBack")) state = BoxState.WentBack;
                    write |= Is(read, "write");
                }
                // There was one, and it was deleted. Never made again without asking.
                else if (!same && Is(core(new JsonObject { ["op"] = "box.none" }), "lost")) return BoxState.Lost;
                if (!write || keyUnsaved) return state;
                var made = core(new JsonObject { ["op"] = "box.write" });
                if (!Is(made, "ok") || made["write"] is not JsonObject w) return state;
                var (result, revision) = await WriteAsync(w);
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
            var (result, revision) = await WriteAsync(write);
            if (result == BoxWrite.Written) Wrote(revision!);
            return result;
        }
        finally { _one.Release(); }
    }

    private Task<(BoxWrite Result, string? Revision)> WriteAsync(JsonObject w) =>
        service.WriteBoxAsync(AccountService.Text(w["body"]) ?? "", AccountService.Text(w["writer"]) ?? "", AccountService.Text(w["signature"]) ?? "");

    private void Wrote(string revision)
    {
        _revision = revision;
        core(new JsonObject { ["op"] = "box.wrote", ["revision"] = revision });
    }

    /// <summary>A box to bridgey_core, with everything the service said about it.</summary>
    internal static JsonObject Read(string op, LockedBox box)
    {
        var command = new JsonObject { ["op"] = op, ["box"] = box.Box, ["revision"] = box.Revision };
        foreach (var key in new[] { "writers", "recoveryWriter" })
            if (box.Answer.ContainsKey(key)) command[key] = box.Answer[key]?.DeepClone();
        return command;
    }

    /// <summary>Another account, another list, or signed out: what was read before says nothing any more.</summary>
    public void Reset() => _revision = null;

    internal static bool Is(JsonNode? node, string key) => (node as JsonObject)?[key] is JsonValue v && v.TryGetValue<bool>(out var on) && on;
}
