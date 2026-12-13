using System.Diagnostics;
using Bridgey.ViewModels;

namespace Bridgey.Platform;

/// <summary>
/// Downloads, asks and installs. Installing starts the checked installer silently, pointed at this copy's folder; it
/// waits for this process to end (<c>/WAITPID</c>, windows/packaging/Bridgey.iss), puts the new files in place and
/// opens Bridgey again.
/// </summary>
internal sealed class UpdateHost(Func<MainWindow?> window, Action quit) : IUpdateHost
{
    // The feed is read whole, so it is capped while it arrives (downloads stream and keep their own cap).
    private static readonly HttpClient Http = new(new HttpClientHandler { AllowAutoRedirect = true })
    {
        Timeout = TimeSpan.FromMinutes(10),
        MaxResponseContentBufferSize = 256 * 1024,
    };

    static UpdateHost()
    {
        Http.DefaultRequestHeaders.UserAgent.ParseAdd($"BridgeyRR-Windows/{Edition.VersionName}");
    }

    public string DownloadFolder => Path.Combine(Paths.DataFolder, "update");

    public async Task<string> FetchAsync(string url, CancellationToken cancel)
    {
        using var response = await Http.GetAsync(url, cancel);
        response.EnsureSuccessStatusCode();
        var text = await response.Content.ReadAsStringAsync(cancel);
        return text.Length <= 256 * 1024 ? text : throw new InvalidDataException("the feed is too large");
    }

    public async Task DownloadAsync(string url, string path, IProgress<double> progress, CancellationToken cancel)
    {
        using var response = await Http.GetAsync(url, HttpCompletionOption.ResponseHeadersRead, cancel);
        response.EnsureSuccessStatusCode();
        var total = response.Content.Headers.ContentLength ?? 0;
        if (total > UpdateLimits.MaxSize) throw new InvalidDataException("the download is too large");
        await using var input = await response.Content.ReadAsStreamAsync(cancel);
        await using var output = File.Create(path);
        var buffer = new byte[256 * 1024];
        long done = 0;
        int n;
        while ((n = await input.ReadAsync(buffer, cancel)) > 0)
        {
            done += n;
            if (done > UpdateLimits.MaxSize) throw new InvalidDataException("the download is too large");
            await output.WriteAsync(buffer.AsMemory(0, n), cancel);
            if (total > 0) progress.Report((double)done / total);
        }
    }

    public async Task<bool> ConfirmAsync(string title, string text) => window() is { } w && await w.Confirm(title, text, "Install");

    public void Install(string setupPath)
    {
        var target = AppContext.BaseDirectory.TrimEnd(Path.DirectorySeparatorChar);
        // Started through the shell, so it inherits none of this process's handles and outlives it cleanly.
        var start = new ProcessStartInfo(setupPath) { UseShellExecute = true };
        foreach (var arg in new[] { "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOCANCEL", $"/DIR={target}", $"/WAITPID={Environment.ProcessId}",
                     $"/LOG={Path.Combine(Paths.DataFolder, "update-setup.log")}" })
            start.ArgumentList.Add(arg);
        Process.Start(start);
        App.Log($"Update {setupPath} started for {target}");
        quit();
    }
}

internal static class UpdateLimits
{
    public const long MaxSize = 150L * 1024 * 1024;
}
