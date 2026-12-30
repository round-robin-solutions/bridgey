using System.Diagnostics;
using FlaUI.Core.AutomationElements;
using FlaUI.Core.Definitions;
using FlaUI.Core.Input;
using Xunit;

namespace Bridgey.UiTests;

/// <summary>
/// What is new in 1.2, against the same scripted peer: a device paired as a guest and a file it sends, an invite, contacts
/// and call history kept on this PC, the Settings sections the first test does not open, and a file that waits to continue.
/// </summary>
public sealed partial class AppTests
{
    [Fact]
    public void GuestsInvitesContactsAndWaitingFiles()
    {
        Directory.CreateDirectory(_shots);
        var large = Path.Combine(Path.GetTempPath(), "Long recording.mov");
        try
        {
            StartPeer();
            var window = Launch("Light", setupDone: true);
            Click(window, "NavPair");
            AGuest(window);
            AnInvite(window);
            PairWithPeer(window);
            ContactsAndCallHistory(window);
            foreach (var section in new[] { "This PC", "Clipboard", "Text messages", "Notifications", "Privacy", "General" })
            {
                Click(window, "NavSettings");
                SelectSection(window, section);
                Shot(window, $"settings-page-{section.ToLowerInvariant().Replace(' ', '-')}-light");
            }
            SelectSection(window, "Notifications");
            ScrollTo(window, "ShareActivity");
            Shot(window, "settings-page-notifications-end-light");

            // The phone goes away in the middle of a large file: the file waits, with Try again and Cancel. The size is only set,
            // never written, so making it takes no time.
            Click(window, "NavHome");
            using (var file = File.Create(large)) file.SetLength(3L << 30);
            var send = new ProcessStartInfo(_exe) { UseShellExecute = false, ArgumentList = { "--send", large } };
            send.Environment["BRIDGEY_DATA_DIR"] = _data;
            Process.Start(send)?.WaitForExit(10_000);
            Find(window, "CancelTransfer");
            _peer!.Kill();
            Find(window, "RetryTransfer");
            WaitFor(() => Find(window, "TransferStatus").Name == "Waiting to continue", "the file waits to continue");
            Shot(window, "home-waiting-light");

            // Calls still shows what is kept here, and says why nobody can be called.
            Click(window, "NavCalls");
            WaitFor(() => window.FindFirstDescendant(c => c.ByName($"Connect {PeerName} to call.")), "the Calls page with the phone away");
            WaitFor(() => Find(window, "CallRows").FindFirstDescendant(c => c.ByName("Anna Kapoor", PropertyConditionFlags.MatchSubstring)), "the kept calls with the phone away");
            Shot(window, "calls-away-light");
            Quit();
        }
        catch
        {
            TryShot("failure-new-pages");
            throw;
        }
        finally
        {
            try { File.Delete(large); }
            catch (IOException) { }
        }
    }

    /// <summary>Pairs the peer as a guest: how long it stays, its file waiting for an answer, then End now.</summary>
    private void AGuest(Window window)
    {
        Find(window, "PairAddress").AsTextBox().Text = $"127.0.0.1:{PeerPort}";
        Click(window, "PairByAddress");
        WaitFor(() => window.FindFirstDescendant(c => c.ByAutomationId("PairingCode"))?.Name is { Length: > 0 } n ? n : null, "the code on this PC");
        TurnOn(window, "PairAsGuest");
        // The three choices are really in the box, not only in the view model.
        var time = Find(window, "GuestTime");
        time.Patterns.ExpandCollapse.Pattern.Expand();
        WaitFor(() => window.FindFirstDescendant(c => c.ByName("Until midnight")), "how long a guest may stay");
        Shot(window, "pair-guest-times-light");
        time.Patterns.ExpandCollapse.Pattern.Collapse();
        Wait.UntilInputIsProcessed(TimeSpan.FromSeconds(1));
        Shot(window, "pair-guest-light");
        Click(window, "ConfirmCode");
        PeerEvent("connected");
        Click(window, "PairedHome");
        WaitFor(() => Find(window, "GuestLabel").Name.StartsWith("Guest, ", StringComparison.Ordinal), "the guest's time on its card");

        var photo = Path.Combine(Path.GetTempPath(), "From a guest.jpg");
        File.WriteAllBytes(photo, new byte[200_000]);
        PeerCommand($"file {photo}");
        Find(window, "AcceptGuestFile");
        Assert.False(File.Exists(Path.Combine(_inbox, "From a guest.jpg")), "a guest's file waits for the answer");
        Shot(window, "home-guest-file-light");
        Click(window, "AcceptGuestFile");
        WaitFor(() => File.Exists(Path.Combine(_inbox, "From a guest.jpg")), "the guest's file after Accept");
        Shot(window, "home-guest-light");

        Click(window, "EndGuest");
        Find(window, "HomePair");
    }

    /// <summary>An invite made here: its code, when it ends and its link, then Cancel. Nobody uses it.</summary>
    private void AnInvite(Window window)
    {
        Click(window, "NavPair");
        Find(window, "PairAddress");
        Shot(window, "pair-light");
        Click(window, "MakeInvite");
        Find(window, "CopyInvite");
        Shot(window, "invite-light");
        // The panel being connected has a Cancel too, but only the panel on screen is in the tree.
        var cancel = WaitFor(() => window.FindFirstDescendant(c => c.ByName("Cancel").And(c.ByControlType(ControlType.Button))), "Cancel under the invite");
        cancel.Patterns.Invoke.Pattern.Invoke();
        Find(window, "PairAddress");
    }

    /// <summary>Settings > Calls: the Calls window, Contacts and Call history, each on and allowed for the phone.</summary>
    private void ContactsAndCallHistory(Window window)
    {
        Click(window, "NavSettings");
        SelectSection(window, "Calls");
        TurnOn(window, "CallsWindowOn");
        TurnOn(window, "CallsAllowed");
        Shot(window, "settings-page-calls-light");
        PeerCommand("feature contacts_sync_draft1 1");
        PeerCommand("feature call_history_sync_draft1 1");
        TurnOn(window, "ContactsSyncOn");
        TurnOn(window, "ContactsAllowed");
        TurnOn(window, "CallHistorySyncOn");
        TurnOn(window, "CallHistoryAllowed");
        ScrollTo(window, "CallHistoryAllowed");
        Shot(window, "settings-page-contacts-light");

        Click(window, "NavCalls");
        WaitFor(() => Find(window, "CallRows").FindFirstDescendant(c => c.ByName("Anna Kapoor", PropertyConditionFlags.MatchSubstring)), "recent calls with contacts kept");
        Find(window, "CallsQuery").AsTextBox().Text = "anna";
        WaitFor(() => Find(window, "CallRows").FindFirstDescendant(c => c.ByName("Anna Kapoor", PropertyConditionFlags.MatchSubstring)), "the kept contact");
        Shot(window, "calls-contact-light");
        Find(window, "CallsQuery").AsTextBox().Text = "";
    }

    private void TurnOn(Window window, string id)
    {
        ScrollTo(window, id);
        var toggle = Find(window, id).Patterns.Toggle.Pattern;
        if (toggle.ToggleState.Value != ToggleState.On) toggle.Toggle();
        WaitFor(() => Find(window, id).Patterns.Toggle.Pattern.ToggleState.Value == ToggleState.On, $"{id} on");
    }

    private void ScrollTo(Window window, string id)
    {
        var element = Find(window, id);
        if (element.Patterns.ScrollItem.IsSupported) element.Patterns.ScrollItem.Pattern.ScrollIntoView();
        else element.Focus();
        Wait.UntilInputIsProcessed(TimeSpan.FromSeconds(1));
    }
}
