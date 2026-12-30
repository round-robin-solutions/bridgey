namespace Bridgey.Accounts;

/// <summary>What the account screens say, in one place.</summary>
public static class AccountText
{
    /// <summary>One sentence for a refusal by bridgey_core or one of the services.</summary>
    public static string Of(string code) => code switch
    {
        "offline" => "This PC is offline.",
        "signed_out" => "Sign in again.",
        "invalid_grant" or "INVALID_EMAIL_OR_PASSWORD" => "The email or password is wrong.",
        "INVALID_CODE" or "INVALID_SETUP_TOKEN" => "This code is wrong or has ended.",
        "ACCOUNT_MISMATCH" or "INVALID_PASSWORD" => "The password is wrong.",
        "ACCOUNT_DISABLED" => "This account is turned off.",
        "SIGN_UP_DISABLED" => "New accounts are closed.",
        "SIGN_UP_DAILY_LIMIT" => "No more accounts can be made by email today. Use Google, or try tomorrow.",
        "slow_down" => "Too many tries. Wait a few minutes.",
        "browser" => "The browser didn't finish signing in.",
        "browser_cancelled" => "Signing in was cancelled in the browser.",
        "no_browser" => "Windows couldn't open your browser.",
        "approval_waiting" => "Another device is already waiting for an answer.",
        "approvals_blocked" => "One of your devices said no. Try again tomorrow, or use your recovery key.",
        "no_box" => "This account has no devices yet.",
        "length" => "A recovery key has 28 characters.",
        "characters" => "A recovery key has only letters and digits, without U.",
        "check" => "There is a typing mistake in this key.",
        "wrong_key" or "cannot_open" => "This key doesn't open this account.",
        "not_connected" => "Open Bridgey on that device first.",
        "full" => "Your list of devices is full. Use your recovery key to start a new one.",
        "too_many" => "You have 20 devices. Remove one first.",
        "remove_first" => "Remove the old one first.",
        "restricted" => "Turn on the usual features for this device first.",
        "newer" => "Your other devices use a newer Bridgey. Update this one.",
        "expired" or "not_found" or "already_answered" => "This request has ended.",
        "other_list" => "This account has other devices on it.",
        "state" => "Bridgey can't read its list of devices.",
        "other_person" => "That is another account.",
        "sign_in_again" => "Sign in again.",
        "storage" => "Bridgey couldn't save the sign-in.",
        "unavailable" => "Round Robin's service isn't answering.",
        _ => "That didn't work.",
    };

    public static (string Title, string Button) Of(TailscaleState state) => state switch
    {
        TailscaleState.Missing => ("Tailscale is not installed", "Get Tailscale"),
        TailscaleState.SignedOut => ("Tailscale is signed out", "Open Tailscale"),
        TailscaleState.NotApproved => ("Your Tailscale network has not approved this PC", "Try again"),
        TailscaleState.NoRights => ("Another Windows user is using Tailscale on this PC", "Try again"),
        _ => ("Tailscale is not connected", "Open Tailscale"),
    };

    public static string Kind(string? platform) => platform switch
    {
        "macos" => "a Mac",
        "windows" => "a Windows PC",
        "linux" => "a Linux computer",
        "ios" => "an iPhone or iPad",
        "android" => "a phone",
        _ => "a device",
    };

    public static string Glyph(string? platform) => platform switch
    {
        "android" or "ios" => "\uE8EA",
        "macos" => "\uE7F8",
        "windows" or "linux" => "\uE7F4",
        _ => "\uE703",
    };

    public static string Date(long unixMs) => unixMs <= 0 ? "" : DateTimeOffset.FromUnixTimeMilliseconds(unixMs).ToLocalTime().ToString("d MMMM yyyy", System.Globalization.CultureInfo.InvariantCulture);

    /// <summary>A recovery key's last four characters as typed: any case, O for 0, I and L for 1.</summary>
    public static string LastFour(string text)
    {
        var plain = new string([.. text.Where(c => !char.IsWhiteSpace(c) && c != '-').Select(c => char.ToUpperInvariant(c) switch { 'O' => '0', 'I' or 'L' => '1', var x => x })]);
        return plain.Length > 4 ? plain[^4..] : plain;
    }
}
