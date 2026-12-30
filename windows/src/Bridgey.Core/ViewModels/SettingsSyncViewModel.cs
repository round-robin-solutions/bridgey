using System.Text.Json.Nodes;

namespace Bridgey.ViewModels;

/// <summary>What a shared setting is on each device (rust/client/src/settings_sync.rs). There is empty while none differs.</summary>
public sealed record SharedRow(bool Pinned, bool Here, IReadOnlyList<(string Name, bool Value)> There)
{
    public bool Differs => There.Count > 0;
    public static SharedRow Same { get; } = new(false, false, []);
}

/// <summary>"Use the same settings as Name?"; no name for all devices on the list this PC joined.</summary>
public sealed record SharedQuestion(string DeviceId, string Name)
{
    public string Title => Name.Length > 0 ? $"Use the same settings as {Name}?" : "Use the same settings as your other devices?";
}

/// <summary>
/// Settings that stay the same on a person's devices. The session client keeps the records and talks to the other devices;
/// this hands it what the person changes here, writes what another device changed, and says what each setting's row shows.
/// </summary>
public sealed class SettingsSyncViewModel
{
    private readonly IBridgeyClient _client;
    private readonly SettingsViewModel _settings;

    /// <summary>A row may read differently: ask again with <see cref="Row"/>.</summary>
    public event Action? Changed;
    /// <summary>A question waits in <see cref="Question"/>.</summary>
    public event Action? QuestionAsked;

    public SettingsSyncViewModel(IBridgeyClient client, SettingsViewModel settings)
    {
        _client = client;
        _settings = settings;
        Command(new JsonObject { ["op"] = "start", ["values"] = Json(settings.Shared), ["defaults"] = Json(SettingsViewModel.SharedDefaults) });
        settings.SharedChanged += values => Command(new JsonObject { ["op"] = "set", ["values"] = Json(values) });
    }

    public SharedRow Row(string key)
    {
        if (!_settings.SyncSettings || State()?["rows"]?[key] is not JsonObject row) return SharedRow.Same;
        var there = new List<(string Name, bool Value)>();
        if (row["there"] is JsonArray devices) there.AddRange(devices.Select(d => (Text(d?["name"]), Bool(d?["value"]))));
        return new SharedRow(Bool(row["pinned"]), Bool(row["here"]), there);
    }

    /// <summary>The first question waiting for the person.</summary>
    public SharedQuestion? Question =>
        (State()?["questions"] as JsonArray)?.FirstOrDefault() is { } q ? new SharedQuestion(Text(q["deviceId"]), Text(q["name"])) : null;

    public void Answer(SharedQuestion question, bool use) => Command(new JsonObject { ["op"] = "answer", ["device"] = question.DeviceId, ["use"] = use });

    public void ApplyToAll(string key) => Command(new JsonObject { ["op"] = "apply_to_all", ["key"] = key });

    /// <summary>Only on this PC.</summary>
    public void Pin(string key, bool on) => Command(new JsonObject { ["op"] = "pin", ["key"] = key, ["on"] = on });

    internal void Handle(BridgeyEvent e)
    {
        switch (e.Name)
        {
            case "apply":
                if (Parse(e.Text)?["values"] is JsonObject values)
                {
                    foreach (var (key, value) in values) _settings.SetShared(key, Bool(value));
                }
                Changed?.Invoke();
                break;
            case "changed":
                Changed?.Invoke();
                break;
            case "question":
                QuestionAsked?.Invoke();
                break;
        }
    }

    private JsonNode? State() => Command(new JsonObject { ["op"] = "state" });

    private JsonNode? Command(JsonObject command)
    {
        try { return Parse(_client.Phone(PhoneArea.Settings, "", command.ToJsonString())); }
        catch (BridgeyException) { return null; }
    }

    private static JsonNode? Parse(string? json)
    {
        try { return json is null ? null : JsonNode.Parse(json); }
        catch (System.Text.Json.JsonException) { return null; }
    }

    private static JsonObject Json(IReadOnlyDictionary<string, bool> values)
    {
        var json = new JsonObject();
        foreach (var (key, on) in values) json[key] = on;
        return json;
    }

    private static bool Bool(JsonNode? node) => node is JsonValue v && v.TryGetValue(out bool on) && on;
    private static string Text(JsonNode? node) => node is JsonValue v && v.TryGetValue(out string? text) ? text ?? "" : "";
}
