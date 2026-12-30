using System.Diagnostics;
using Bridgey.Accounts;
using Microsoft.Windows.AppNotifications.Builder;
using Windows.ApplicationModel.DataTransfer;

namespace Bridgey.Platform;

/// <summary>What the Account page needs from Windows (Bridgey.Core's <see cref="IAccountHost"/>).</summary>
internal sealed class AccountWindowsHost(Func<MainWindow?> window, Notifications notifications) : IAccountHost
{
    public const string Tag = "account";
    private static string TailscaleFolder => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "Tailscale");

    public async Task<UnlockAnswer> UnlockAsync(string reason)
    {
        if (window() is not { } w) return UnlockAnswer.Cancelled;
        w.ShowAnimated();
        return await ScreenLock.AskAsync(w.Handle, reason);
    }

    public void OpenLockSettings() => Start("ms-settings:signinoptions");

    public bool OpenBrowser(string url) => new BrowserLinks().Open(url);

    /// <summary>Only where Tailscale's installer puts it: a program of that name elsewhere is not asked.</summary>
    public Task<TailscaleState> TailscaleAsync()
    {
        var program = Path.Combine(TailscaleFolder, "tailscale.exe");
        return Tailscale.AskAsync(File.Exists(program) ? program : null);
    }

    public void OpenTailscale()
    {
        var app = Path.Combine(TailscaleFolder, "tailscale-ipn.exe");
        if (File.Exists(app)) Start(app);
    }

    private static void Start(string what)
    {
        try { Process.Start(new ProcessStartInfo(what) { UseShellExecute = true }); }
        catch (Exception e) when (e is System.ComponentModel.Win32Exception or InvalidOperationException or FileNotFoundException)
        {
            App.Log($"Couldn't open a settings page or Tailscale: {e.Message}");
        }
    }

    public void CopySecret(string text)
    {
        var data = new DataPackage();
        data.SetText(text);
        try { Clipboard.SetContentWithOptions(data, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false }); }
        catch (Exception e) when (e is System.Runtime.InteropServices.COMException or UnauthorizedAccessException) { }
    }

    public async Task<string?> SaveAsync(string name, string kind) => window() is { } w ? await w.PickSave(name, kind) : null;

    public async Task<bool> ConfirmAsync(string title, string text, string action) => window() is { } w && await w.Confirm(title, text, action);

    public void Notify(string title, string? request = null)
    {
        // The page itself is in front: it shows the question already.
        if (window() is { IsInFront: true, OnAccountPage: true }) return;
        var builder = new AppNotificationBuilder().AddArgument("action", "account").AddText(title);
        if (request is not null)
            builder.AddButton(new AppNotificationButton("Continue").AddArgument("action", "accountYes").AddArgument("id", request))
                .AddButton(new AppNotificationButton("Not me").AddArgument("action", "accountNo").AddArgument("id", request));
        notifications.Show(builder, "Bridgey", title, Tag, Tag);
    }

    public void RemoveNotice() => notifications.Remove(Tag, Tag);

    public void Show() => window()?.OpenSettings("account");
}
