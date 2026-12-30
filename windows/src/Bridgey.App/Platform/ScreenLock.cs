using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Bridgey.Accounts;
using Windows.Security.Credentials.UI;

namespace Bridgey.Platform;

/// <summary>
/// Asks the person to prove it is them, before a change to their list of devices: Windows Hello (PIN, face or
/// fingerprint) where it is set up, else their Windows password. Bridgey never keeps or logs what is typed.
/// </summary>
internal static class ScreenLock
{
    public static async Task<UnlockAnswer> AskAsync(nint window, string reason)
    {
        try
        {
            if (await UserConsentVerifier.CheckAvailabilityAsync() == UserConsentVerifierAvailability.Available)
            {
                switch (await UserConsentVerifierInterop.RequestVerificationForWindowAsync(window, reason))
                {
                    case UserConsentVerificationResult.Verified: return UnlockAnswer.Unlocked;
                    case UserConsentVerificationResult.Canceled or UserConsentVerificationResult.RetriesExhausted: return UnlockAnswer.Cancelled;
                }
            }
        }
        catch (Exception e)
        {
            App.Log($"Windows Hello is not available: {e.Message}");
        }
        return await Task.Run(() => WindowsPassword.Ask(window, reason));
    }
}

/// <summary>Windows' own password dialog for the signed-in user, checked by Windows.</summary>
internal static unsafe partial class WindowsPassword
{
    private const uint CurrentUserOnly = 0x200, Unprotect = 0x1;
    private const uint Interactive = 2;
    private const int Cancelled = 1223, WrongPassword = 1326, NoPassword = 1327;

    [StructLayout(LayoutKind.Sequential)]
    private struct UiInfo
    {
        public int Size;
        public nint Parent;
        public char* Message;
        public char* Caption;
        public nint Banner;
    }

    [LibraryImport("credui.dll", EntryPoint = "CredUIPromptForWindowsCredentialsW")]
    private static partial uint Prompt(UiInfo* info, uint error, uint* package, void* given, uint givenSize, void** typed, uint* typedSize, int* save, uint flags);

    [LibraryImport("credui.dll", EntryPoint = "CredUnPackAuthenticationBufferW", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool Unpack(uint flags, void* buffer, uint size, char* user, uint* userLength, char* domain, uint* domainLength, char* password, uint* passwordLength);

    [LibraryImport("advapi32.dll", EntryPoint = "LogonUserW", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool LogOn(char* user, char* domain, char* password, uint type, uint provider, nint* token);

    [LibraryImport("kernel32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool CloseHandle(nint handle);

    public static UnlockAnswer Ask(nint window, string reason)
    {
        var error = 0u;
        for (var tries = 0; tries < 3; tries++)
        {
            void* typed = null;
            uint size = 0, package = 0;
            var save = 0;
            uint result;
            fixed (char* message = reason)
            fixed (char* caption = Edition.DisplayName)
            {
                var info = new UiInfo { Size = sizeof(UiInfo), Parent = window, Message = message, Caption = caption };
                result = Prompt(&info, error, &package, null, 0, &typed, &size, &save, CurrentUserOnly);
            }
            if (result == Cancelled) return UnlockAnswer.Cancelled;
            if (result != 0)
            {
                App.Log($"The Windows password dialog failed ({result})");
                return UnlockAnswer.Cancelled;
            }
            int code;
            try { code = Check(typed, size); }
            finally
            {
                if (typed != null)
                {
                    CryptographicZero(typed, size);
                    Win32.CoTaskMemFree(typed);
                }
            }
            if (code == 0) return UnlockAnswer.Unlocked;
            // The right answer for a user without a password: Windows lets nobody sign in that way but at the screen.
            if (code == NoPassword) return UnlockAnswer.NoLock;
            error = WrongPassword;
        }
        return UnlockAnswer.Cancelled;
    }

    /// <summary>0 when Windows accepts the password and it is this user's, else Windows' error.</summary>
    private static int Check(void* typed, uint size)
    {
        const int max = 514;
        var user = stackalloc char[max];
        var domain = stackalloc char[max];
        var password = stackalloc char[max];
        uint userLength = max, domainLength = max, passwordLength = max;
        try
        {
            if (!Unpack(Unprotect, typed, size, user, &userLength, domain, &domainLength, password, &passwordLength)) return WrongPassword;
            // "PC\name" and "MicrosoftAccount\name@example.com" arrive in one piece.
            var name = user;
            var place = *domain == 0 ? null : domain;
            for (var c = user; *c != 0; c++)
            {
                if (*c != '\\') continue;
                *c = '\0';
                place = user;
                name = c + 1;
                break;
            }
            nint token;
            if (!LogOn(name, place, password, Interactive, 0, &token)) return Marshal.GetLastPInvokeError();
            try
            {
                using var given = new WindowsIdentity(token);
                using var here = WindowsIdentity.GetCurrent();
                // Another user of this PC with a password of their own is not the person.
                return given.User is { } sid && sid == here.User ? 0 : WrongPassword;
            }
            finally { CloseHandle(token); }
        }
        finally { CryptographicZero(password, max * sizeof(char)); }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void CryptographicZero(void* memory, uint bytes) => System.Security.Cryptography.CryptographicOperations.ZeroMemory(new Span<byte>(memory, checked((int)bytes)));
}
