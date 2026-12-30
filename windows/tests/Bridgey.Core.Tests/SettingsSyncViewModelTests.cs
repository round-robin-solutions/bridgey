using System.Text.Json.Nodes;
using Bridgey.ViewModels;
using Xunit;

namespace Bridgey.Tests;

/// <summary>Settings that stay the same on a person's devices: what goes to the session client and what it changes here.</summary>
public sealed class SettingsSyncViewModelTests
{
    private readonly FakeClient _client = new();
    private readonly SettingsViewModel _settings = new(new AppSettings(), _ => { }, "PC");

    private List<JsonNode> Commands(string op) =>
        _client.PhoneCommands.Where(c => c.Area == PhoneArea.Settings && c.Device.Length == 0).Select(c => JsonNode.Parse(c.Command)!).Where(c => (string?)c["op"] == op).ToList();

    [Fact]
    public void SendsWhatThePersonChangesAndWritesWhatAnotherDeviceDid()
    {
        var sync = new SettingsSyncViewModel(_client, _settings);
        Assert.True((bool)Commands("start").Single()["values"]!["feature.links"]!);
        _settings.Links = false;
        _settings.SendToMenu = !_settings.SendToMenu;
        var set = Commands("set").Single()["values"]!.AsObject();
        Assert.Equal(["feature.links"], set.Select(v => v.Key));
        Assert.False((bool)set["feature.links"]!);

        sync.Handle(new BridgeyEvent(BridgeyEventKind.Settings, 0, 0, "", "apply", """{"values":{"feature.media":true,"feature.unknown":true},"from":"Phone"}""", null));
        Assert.True(_settings.Media);
    }

    [Fact]
    public void ARowShowsOnlyWhatDiffers()
    {
        _client.PhoneAnswers["state"] = """{"ok":true,"rows":{"feature.links":{"pinned":true,"here":true,"there":[{"name":"Phone","value":false}]}},"questions":[{"deviceId":"list","name":""}]}""";
        var sync = new SettingsSyncViewModel(_client, _settings);
        var row = sync.Row("feature.links");
        Assert.True(row is { Pinned: true, Here: true, Differs: true });
        Assert.Equal(("Phone", false), row.There.Single());
        Assert.False(sync.Row("feature.files").Differs);
        Assert.Equal("Use the same settings as your other devices?", sync.Question!.Title);
        sync.Answer(sync.Question!, use: false);
        Assert.Equal("list", (string?)Commands("answer").Single()["device"]);
        _settings.SyncSettings = false;
        Assert.False(sync.Row("feature.links").Differs);
    }

    /// <summary>Every shared setting is read and written under the same key.</summary>
    [Fact]
    public void SharedSettingsRoundTrip()
    {
        foreach (var (key, on) in SettingsViewModel.SharedDefaults)
        {
            var settings = new SettingsViewModel(new AppSettings(), _ => { }, "PC");
            settings.SetShared(key, !on);
            Assert.Equal([key], settings.Shared.Where(s => s.Value != SettingsViewModel.SharedDefaults[s.Key]).Select(s => s.Key));
        }
    }
}
