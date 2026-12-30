namespace Bridgey.Accounts;

/// <summary>What asking for the Windows PIN, face, fingerprint or password came to.</summary>
public enum UnlockAnswer
{
    Unlocked,
    Cancelled,
    /// <summary>This Windows user has neither a PIN nor a password.</summary>
    NoLock,
}

/// <summary>What the account screens need from Windows.</summary>
public interface IAccountHost
{
    /// <summary>Asks the person to prove it is them, right before a change to the list.</summary>
    Task<UnlockAnswer> UnlockAsync(string reason);
    void OpenLockSettings();
    bool OpenBrowser(string url);
    Task<TailscaleState> TailscaleAsync();
    void OpenTailscale();
    /// <summary>Copies the recovery key, kept out of clipboard history, other devices and Automatic clipboard.</summary>
    void CopySecret(string text);
    /// <summary>Where to save a file, or null when the person cancels.</summary>
    Task<string?> SaveAsync(string name, string kind);
    Task<bool> ConfirmAsync(string title, string text, string action);
    /// <summary>A notification that opens the Account page. With a request it can be answered there too.</summary>
    void Notify(string title, string? request = null);
    void RemoveNotice();
    /// <summary>Brings the window forward on the Account page.</summary>
    void Show();
}

/// <summary>One page with the recovery key, as a PDF made here: nothing else sees the key.</summary>
public static class RecoveryPdf
{
    public static byte[] Make(string key)
    {
        var groups = key.Split('-');
        var lines = new[] { string.Join("   ", groups.Take(4)), string.Join("   ", groups.Skip(4)) };
        // Letters and digits only, so nothing needs escaping inside the brackets.
        var page = $"BT /F1 22 Tf 72 740 Td (Bridgey recovery key) Tj ET\nBT /F2 24 Tf 72 680 Td ({lines[0]}) Tj 0 -40 Td ({lines[1]}) Tj ET";
        string[] objects =
        [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> /Contents 4 0 R >>",
            $"<< /Length {page.Length} >>\nstream\n{page}\nendstream",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier-Bold >>",
        ];
        var pdf = new System.Text.StringBuilder("%PDF-1.4\n");
        var offsets = new List<int>();
        for (var i = 0; i < objects.Length; i++)
        {
            offsets.Add(pdf.Length);
            pdf.Append($"{i + 1} 0 obj\n{objects[i]}\nendobj\n");
        }
        var table = pdf.Length;
        pdf.Append($"xref\n0 {objects.Length + 1}\n0000000000 65535 f \n");
        foreach (var offset in offsets) pdf.Append($"{offset:D10} 00000 n \n");
        pdf.Append($"trailer\n<< /Size {objects.Length + 1} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n");
        return System.Text.Encoding.ASCII.GetBytes(pdf.ToString());
    }
}
