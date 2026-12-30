using Bridgey.ViewModels;
using Xunit;

namespace Bridgey.Tests;

/// <summary>A guest on this PC: its label, its files waiting for an answer, text to read, and nothing sent to it by itself.</summary>
public sealed class GuestViewModelTests
{
    private const string Phone = "11111111-1111-4111-8111-111111111111";
    private const string Shown = """{"files":true,"links":true,"guest_draft1":true}""";
    private readonly FakeClient _client = new();
    private readonly FakeClipboard _clipboard = new();

    private MainViewModel Guest()
    {
        _client.State.Devices.Add(new SnapshotDevice
        {
            DeviceId = Phone, Name = "Pixel 9", Connected = true, Local = new() { ["files"] = true, ["links"] = true, ["guest_draft1"] = true },
            Guest = new SnapshotGuest { SecondsLeft = 2_880, Own = true },
        });
        var model = new MainViewModel(_client, new SettingsViewModel(new AppSettings(), _ => { }, "Test PC"), new InlineDispatcher(), _clipboard, new FakeAlerts(), new FakeFiles());
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Features, 0, 0, Phone, null, Shown, Shown));
        return model;
    }

    [Fact]
    public void AGuestShowsItsTimeAndTakesTextOnlyFromThePerson()
    {
        var model = Guest();
        var device = Assert.Single(model.Devices);
        Assert.Equal("Guest, 48 min left", device.GuestText);
        Assert.True(device.CanSendText);
        Assert.False(device.ClipboardReady);
        Assert.False(model.SendText(device, "copied here", automatic: true));
        Assert.True(model.SendText(device, "Platform 4"));
        Assert.Contains($"guest-text {Phone} Platform 4", _client.Calls);
        Assert.Empty(_client.Sent);
        Assert.DoesNotContain(_client.Calls, c => c.StartsWith($"feature {Phone}"));
    }

    [Fact]
    public void AFileWaitsForAnAnswerAndTextForCopy()
    {
        var model = Guest();
        _client.Emit(new BridgeyEvent(BridgeyEventKind.GuestFile, 1, 9, Phone, "a.jpg", null, null, 0, 1_000));
        Assert.True(model.HasGuestFile);
        model.AcceptAllGuestFiles();
        Assert.Contains("guest-answer 9 True True", _client.Calls);
        Assert.False(model.HasGuestFile);

        _client.Emit(new BridgeyEvent(BridgeyEventKind.GuestText, 0, 0, Phone, null, "Platform 4", null));
        Assert.Null(_clipboard.Text);
        model.CopyGuestText();
        Assert.Equal("Platform 4", _clipboard.Text);
        Assert.False(model.HasGuestText);
    }

    [Fact]
    public void MidnightIsTheNextOneHere()
    {
        Assert.Equal(TimeSpan.FromMinutes(45), PairingViewModel.GuestTime(2, new DateTime(2026, 12, 30, 23, 15, 0)));
        Assert.Equal(TimeSpan.FromHours(1), PairingViewModel.GuestTime(0, DateTime.Now));
    }
}
