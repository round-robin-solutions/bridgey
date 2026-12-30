using System.Diagnostics;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Bridgey.Accounts;

/// <summary>Whether this PC's Tailscale can be used, only to say what is missing.</summary>
public enum TailscaleState
{
    Ready,
    Missing,
    Stopped,
    SignedOut,
    /// <summary>The network's administrator has not approved this PC.</summary>
    NotApproved,
    /// <summary>Tailscale runs for another Windows user, or refuses this one.</summary>
    NoRights,
}

/// <summary>
/// What `tailscale status` says about this PC. It decides nothing about who another device is: bridgey_core asks
/// Tailscale that itself, with the check every platform shares.
/// </summary>
public static class Tailscale
{
    private static readonly TimeSpan Limit = TimeSpan.FromSeconds(5);

    /// <param name="program">The full path of the tailscale command, or null when it is not installed.</param>
    public static async Task<TailscaleState> AskAsync(string? program)
    {
        if (program is null) return TailscaleState.Missing;
        var start = new ProcessStartInfo(program)
        {
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true,
            ArgumentList = { "status", "--json", "--peers=false" },
        };
        try
        {
            using var process = Process.Start(start);
            if (process is null) return TailscaleState.Missing;
            using var limit = new CancellationTokenSource(Limit);
            try
            {
                var output = process.StandardOutput.ReadToEndAsync(limit.Token);
                var errors = process.StandardError.ReadToEndAsync(limit.Token);
                await process.WaitForExitAsync(limit.Token).ConfigureAwait(false);
                return Read(await output.ConfigureAwait(false), await errors.ConfigureAwait(false));
            }
            catch (OperationCanceledException)
            {
                process.Kill(entireProcessTree: true);
                return TailscaleState.Stopped;
            }
        }
        catch (Exception e) when (e is System.ComponentModel.Win32Exception or InvalidOperationException or IOException)
        {
            return TailscaleState.Stopped;
        }
    }

    internal static TailscaleState Read(string output, string errors)
    {
        string? state = null;
        try { state = JsonNode.Parse(output)?["BackendState"]?.GetValue<string>(); }
        catch (Exception e) when (e is JsonException or InvalidOperationException) { }
        if (state is not null)
            return state switch
            {
                "Running" => TailscaleState.Ready,
                "NeedsLogin" => TailscaleState.SignedOut,
                "NeedsMachineAuth" => TailscaleState.NotApproved,
                "InUseOtherUser" => TailscaleState.NoRights,
                _ => TailscaleState.Stopped,
            };
        bool Says(string words) => errors.Contains(words, StringComparison.OrdinalIgnoreCase) || output.Contains(words, StringComparison.OrdinalIgnoreCase);
        return Says("access denied") || Says("access is denied") || Says("permission denied") || Says("in use by") ? TailscaleState.NoRights : TailscaleState.Stopped;
    }
}
