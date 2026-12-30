using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using Bridgey.Native;

namespace Bridgey;

/// <summary>What happened, from bridgey_core's event queue (BridgeyEventKind in bridgey_core.h).</summary>
public enum BridgeyEventKind : uint
{
    DeviceFound = 1,
    DeviceLost = 2,
    PairingRequest = 3,
    PairingWaiting = 4,
    PairingCode = 5,
    PairingFinished = 6,
    Connected = 7,
    Disconnected = 8,
    Features = 9,
    Clipboard = 10,
    ClipboardSent = 11,
    Ping = 12,
    PingResult = 13,
    TrustChanged = 14,
    EventsDropped = 15,
    Error = 16,
    /// <summary>A file is coming in. Id = transfer, Name, Extra = MIME type, Total = size.</summary>
    FileIncoming = 17,
    /// <summary>Id = transfer, Status = 1 incoming or 0 outgoing, Bytes, Total.</summary>
    FileProgress = 18,
    /// <summary>Id = transfer, Name = the name it was saved under, Status = 1 incoming, Text = where (incoming).</summary>
    FileDone = 19,
    /// <summary>Id = transfer, Name, Status = 1 incoming, Text = reason.</summary>
    FileFailed = 20,
    /// <summary>A link from a device. Text = the link, Status = 1 when it opens now (Open links right away).</summary>
    Link = 21,
    /// <summary>The answer to a link this device sent. Id = request, Status = SendStatus, Text = "opened" when opened there.</summary>
    LinkSent = 22,
    Battery = 23,
    FindRequested = 24,
    FindState = 25,
    Notification = 26,
    NotificationRemoved = 27,
    CodesStatus = 28,
    CodesAdvertise = 29,
    MediaCommand = 30,
    ConnectState = 31,
    /// <summary>The phone's text messages. Name = what changed, Id = the request it answers, Text = JSON detail.</summary>
    Sms = 32,
    /// <summary>The Calls window, as <see cref="Sms"/>.</summary>
    Calls = 33,
    /// <summary>The phone's files, as <see cref="Sms"/>.</summary>
    PhoneFiles = 34,
    /// <summary>The phone's screen, as <see cref="Sms"/>.</summary>
    Screen = 35,
    /// <summary>Contacts and call history kept here, as <see cref="Sms"/>.</summary>
    Phonebook = 37,
    /// <summary>A guest's file waits for the person. Id = transfer, Name, Total = size.</summary>
    GuestFile = 40,
    /// <summary>Text over a guest link, to read or copy.</summary>
    GuestText = 41,
    /// <summary>A guest link began or its end moved.</summary>
    GuestChanged = 42,
    /// <summary>The guest reached the limit on files (once per guest link).</summary>
    GuestLimit = 43,
    /// <summary>A guest link ended and is deleted here. Status = 1 when the other device ended it.</summary>
    GuestEnded = 44,
    /// <summary>Settings that stay the same on a person's devices. Name = what changed, Text = JSON detail; no device.</summary>
    Settings = 45,
    /// <summary>The signed list of the person's own devices, as <see cref="Sms"/>.</summary>
    Account = 55,
    /// <summary>
    /// Not from the library: BridgeyClient folds the four file events into one per change, with the whole transfer as
    /// <see cref="TransferInfo"/> JSON in Text and its <see cref="TransferState"/> in Status. Id = transfer.
    /// </summary>
    Transfer = 1000,
}

/// <summary>BridgeyPhoneArea: which of the phone's own features a <see cref="IBridgeyClient.Phone"/> command is for.</summary>
public enum PhoneArea : uint
{
    Sms = 1,
    Calls = 2,
    PhoneFiles = 3,
    Screen = 4,
    Phonebook = 6,
    /// <summary>About all devices: the device ID is empty.</summary>
    Settings = 9,
    /// <summary>The signed list of the person's own devices. The device ID of these commands is empty.</summary>
    Account = 10,
}

/// <summary>This PC's activity for presence.state (bridgey_set_presence).</summary>
public enum PresenceState
{
    Input = 0,
    Locked = 1,
    Unknown = 2,
}

/// <summary>BridgeyTransferState: where a file going either way is.</summary>
public enum TransferState
{
    Queued = 0,
    Offered = 1,
    Sending = 2,
    Receiving = 3,
    Done = 4,
    Rejected = 5,
    Cancelled = 6,
    Failed = 7,
    Interrupted = 8,
    /// <summary>The connection dropped or Bridgey restarted; it goes on by itself when the device is back.</summary>
    Waiting = 9,
}

/// <summary>BridgeySendStatus: the result of a clipboard send or a ping.</summary>
public enum SendStatus
{
    Delivered = 0,
    Rejected = 1,
    TimedOut = 2,
    Failed = 3,
}

/// <summary>One event. Which fields are set depends on the kind (bridgey_core.h documents each).</summary>
public sealed record BridgeyEvent(BridgeyEventKind Kind, int Status, ulong Id, string? DeviceId, string? Name, string? Text, string? Extra, ulong Bytes = 0, ulong Total = 0);

/// <summary>A call bridgey_core refused, with its BRIDGEY_ERR_* code.</summary>
public sealed class BridgeyException(int code) : Exception(Describe(code))
{
    public const int InvalidArgument = -1;
    public const int NotConnected = -2;
    public const int FeatureOff = -3;
    public const int TooLarge = -4;
    public const int UnknownDevice = -5;
    public const int Stopped = -6;
    public const int Storage = -7;
    public const int Io = -8;

    public int Code { get; } = code;

    public static string Describe(int code) => code switch
    {
        InvalidArgument => "That isn't valid.",
        NotConnected => "That device isn't connected.",
        FeatureOff => "That's turned off on one of the devices.",
        TooLarge => "That's too large to send.",
        UnknownDevice => "Bridgey can't find that device.",
        Stopped => "Bridgey has stopped.",
        Storage => "Bridgey couldn't read or save its pairing data.",
        Io => "Bridgey couldn't use the network. Another app may be using port 42458.",
        _ => $"Something went wrong ({code}).",
    };
}

/// <summary>Where the identity and trusted devices are kept (DPAPI-protected files on Windows).</summary>
public interface ISecretStore
{
    byte[]? Load(string key);
    void Store(string key, byte[] value);
    void Remove(string key);
}

/// <summary>Keeps nothing past the process: tests and throwaway peers.</summary>
public sealed class MemorySecretStore : ISecretStore
{
    private readonly Dictionary<string, byte[]> _values = new();

    public byte[]? Load(string key)
    {
        lock (_values) return _values.TryGetValue(key, out var v) ? v : null;
    }

    public void Store(string key, byte[] value)
    {
        lock (_values) _values[key] = value;
    }

    public void Remove(string key)
    {
        lock (_values) _values.Remove(key);
    }
}

public sealed class ClientOptions
{
    public required string DeviceName { get; init; }
    public string Platform { get; init; } = "windows";
    /// <summary>0 is Bridgey's port, 42458.</summary>
    public ushort Port { get; init; }
    public bool Listen { get; init; } = true;
    public bool Discovery { get; init; } = true;
    public uint EventCapacity { get; init; }
}

/// <summary>What the app needs from the session client; the view models are tested against a fake.</summary>
public interface IBridgeyClient : IDisposable
{
    string DeviceId { get; }
    event Action<BridgeyEvent>? EventReceived;
    Snapshot Snapshot();
    void SetDeviceName(string name);
    void AllowPairing(TimeSpan duration);
    ulong Pair(string? deviceId, string? host, ushort port);
    void ConfirmPairing(ulong pairing, bool accept);
    /// <summary>The code matches, and the other device is a guest here for this long.</summary>
    void ConfirmPairingAsGuest(ulong pairing, TimeSpan duration);
    void EndGuest(string deviceId);
    /// <summary>An hour more, at most 24 hours from now.</summary>
    void ExtendGuest(string deviceId);
    /// <summary>The answer to a GuestFile event; <paramref name="all"/> accepts every file from that guest until it ends.</summary>
    void AnswerGuestFile(ulong transfer, bool accept, bool all);
    void AcceptAllFromGuest(string deviceId, bool on);
    /// <summary>Text the other person reads and may copy; the result is a ClipboardSent event.</summary>
    ulong SendGuestText(string deviceId, string text);
    void CancelPairing(ulong pairing);
    /// <summary>Invites (bridgey_invite): JSON with an "op" of make, accept, cancel or usual, answered at once.</summary>
    string Invite(string command);
    void Forget(string deviceId);
    ulong SendClipboard(string deviceId, string text);
    ulong Ping(string deviceId);
    void SetFeature(string? deviceId, string key, bool on);
    void AddDiscovered(string? deviceId, string? name, string? platform, string host, ushort port);
    void NetworkChanged();
    /// <summary>Where received files go; null refuses files.</summary>
    void SetReceiveDir(string? folder);
    /// <summary>Queues a file for a connected device; the result is the request ID its Transfer events carry.</summary>
    ulong SendFile(string deviceId, string path);
    void CancelTransfer(ulong request);
    /// <summary>A file that waits to continue goes now, when its device is connected.</summary>
    void RetryTransfer(ulong request);
    /// <summary>This PC's battery, or null when it has none.</summary>
    void SetBattery(int? level, bool charging);
    void Find(string deviceId, bool ring);
    void FindStopped(string deviceId);
    void DismissNotification(string deviceId, string notificationId);
    void NotificationAction(string deviceId, string notificationId, string token, string? reply);
    void SetCodes(bool sms, bool email);
    void CodesLinkRequest(string deviceId);
    void CodesAdvertiseResult(string deviceId, string serviceUuid, bool ok, string? reason);
    void SetPresence(PresenceState state, uint idleSeconds);
    ulong SendLink(string deviceId, string url);
    void SetLinksOpen(bool on);
    void MediaResult(string deviceId, string requestId, bool accepted);
    /// <summary>This PC's player as media.state JSON, or null when nothing plays.</summary>
    void SetMediaState(string? json);
    void SetConnect(bool on, string? controlUrl);
    /// <summary>
    /// A command for one of the phone's own features (bridgey_phone): JSON with an "op", answered at once with
    /// {"ok": true, ...} or {"ok": false, "error": ...}. Answers from the phone arrive later as the area's events.
    /// </summary>
    string Phone(PhoneArea area, string deviceId, string command);
    /// <summary>
    /// The next whole frame of a phone's screen (bridgey_screen_frame): 1 with <paramref name="length"/> bytes in
    /// <paramref name="buffer"/>, 0 after the timeout, <see cref="BridgeyException.TooLarge"/> with the size needed,
    /// <see cref="BridgeyException.NotConnected"/> once the stream has ended. Flags: bit 0 a key frame.
    /// </summary>
    int ScreenFrame(ulong stream, uint timeoutMs, byte[] buffer, out int length, out long captureMicros, out uint flags);
}

/// <summary>
/// The managed side of bridgey_core: one client, one background thread that drains its event queue and raises
/// <see cref="EventReceived"/> on that thread. Dispose stops the client, waits for the thread and frees it.
/// </summary>
public sealed unsafe class BridgeyClient : IBridgeyClient
{
    private readonly ulong _handle;
    private readonly GCHandle _store;
    private readonly Thread _pump;
    private int _disposed;

    public string DeviceId { get; }
    public event Action<BridgeyEvent>? EventReceived;

    private BridgeyClient(ulong handle, GCHandle store)
    {
        _handle = handle;
        _store = store;
        DeviceId = TakeString(NativeMethods.bridgey_device_id(handle)) ?? "";
        _pump = new Thread(Pump) { IsBackground = true, Name = "Bridgey events" };
        _pump.Start();
    }

    /// <summary>The library's own version, for About.</summary>
    public static string LibraryVersion => Marshal.PtrToStringUTF8((nint)NativeMethods.bridgey_version()) ?? "";

    public static BridgeyClient Start(ClientOptions options, ISecretStore store)
    {
        if (NativeMethods.bridgey_abi_version() != NativeMethods.AbiVersion)
            throw new InvalidOperationException("bridgey_core.dll is from another version of Bridgey.");
        var storeHandle = GCHandle.Alloc(store);
        var name = Utf8(options.DeviceName);
        var platform = Utf8(options.Platform);
        try
        {
            fixed (byte* namePtr = name)
            fixed (byte* platformPtr = platform)
            {
                var config = new BridgeyConfig
                {
                    StructSize = (uint)sizeof(BridgeyConfig),
                    Port = options.Port,
                    Listen = options.Listen ? (byte)1 : (byte)0,
                    Discovery = options.Discovery ? (byte)1 : (byte)0,
                    EventCapacity = options.EventCapacity,
                    DeviceName = namePtr,
                    Platform = platformPtr,
                    DataDir = null,
                };
                var storage = new BridgeyStorage
                {
                    Context = GCHandle.ToIntPtr(storeHandle),
                    Load = &LoadValue,
                    Store = &StoreValue,
                    Remove = &RemoveValue,
                };
                ulong handle;
                Check(NativeMethods.bridgey_client_new(&config, &storage, &handle));
                return new BridgeyClient(handle, storeHandle);
            }
        }
        catch
        {
            storeHandle.Free();
            throw;
        }
    }

    private static byte[] Utf8(string text) => Encoding.UTF8.GetBytes(text + "\0");

    private static void Check(int code)
    {
        if (code < 0) throw new BridgeyException(code);
    }

    private static string? TakeString(byte* text)
    {
        if (text == null) return null;
        try { return Marshal.PtrToStringUTF8((nint)text); }
        finally { NativeMethods.bridgey_string_free(text); }
    }

    private static ISecretStore StoreOf(nint context) => (ISecretStore)GCHandle.FromIntPtr(context).Target!;

    // Storage callbacks run on bridgey_core's threads; exceptions never cross back into native code.
    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int LoadValue(nint context, byte* key, nint buffer)
    {
        try
        {
            var value = StoreOf(context).Load(Marshal.PtrToStringUTF8((nint)key)!);
            if (value is null) return 0;
            fixed (byte* data = value) return NativeMethods.bridgey_buffer_set(buffer, data, (nuint)value.Length) == 0 ? 1 : -1;
        }
        catch { return -1; }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int StoreValue(nint context, byte* key, byte* data, nuint length)
    {
        try
        {
            StoreOf(context).Store(Marshal.PtrToStringUTF8((nint)key)!, new ReadOnlySpan<byte>(data, checked((int)length)).ToArray());
            return 0;
        }
        catch { return -1; }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int RemoveValue(nint context, byte* key)
    {
        try
        {
            StoreOf(context).Remove(Marshal.PtrToStringUTF8((nint)key)!);
            return 0;
        }
        catch { return -1; }
    }

    private void Pump()
    {
        while (true)
        {
            BridgeyNativeEvent* native;
            var rc = NativeMethods.bridgey_next_event(_handle, 500, &native);
            if (rc < 0) return;
            if (rc == 0) continue;
            BridgeyEvent e;
            try
            {
                e = new BridgeyEvent((BridgeyEventKind)native->Kind, native->Status, native->Id, native->DeviceId.Read(), native->Name.Read(), native->Text.Read(), native->Extra.Read(), native->Bytes, native->Total);
            }
            finally
            {
                NativeMethods.bridgey_event_free(native);
            }
            if (Transfers.Fold(e) is { } transfer) e = transfer;
            try { EventReceived?.Invoke(e); }
            catch (Exception ex) { System.Diagnostics.Debug.WriteLine($"Bridgey event handler failed: {ex}"); }
        }
    }

    public Snapshot Snapshot()
    {
        var json = TakeString(NativeMethods.bridgey_snapshot(_handle)) ?? throw new BridgeyException(BridgeyException.Stopped);
        return JsonSerializer.Deserialize(json, BridgeyJson.Default.Snapshot) ?? throw new BridgeyException(BridgeyException.Stopped);
    }

    public void SetDeviceName(string name) => Check(NativeMethods.bridgey_set_device_name(_handle, name));

    public void AllowPairing(TimeSpan duration) => Check(NativeMethods.bridgey_allow_pairing(_handle, (uint)Math.Clamp(duration.TotalSeconds, 0, 600)));

    public ulong Pair(string? deviceId, string? host, ushort port)
    {
        ulong pairing;
        Check(NativeMethods.bridgey_pair(_handle, deviceId, host, port, &pairing));
        return pairing;
    }

    public void ConfirmPairing(ulong pairing, bool accept) => Check(NativeMethods.bridgey_pair_confirm(_handle, pairing, accept ? (byte)1 : (byte)0));

    public void ConfirmPairingAsGuest(ulong pairing, TimeSpan duration) =>
        Check(NativeMethods.bridgey_pair_confirm_guest(_handle, pairing, (uint)Math.Clamp(Math.Ceiling(duration.TotalSeconds), 60, 86_400)));

    public void EndGuest(string deviceId) => Check(NativeMethods.bridgey_guest_end(_handle, deviceId));

    public void ExtendGuest(string deviceId) => Check(NativeMethods.bridgey_guest_extend(_handle, deviceId));

    public void AnswerGuestFile(ulong transfer, bool accept, bool all) =>
        Check(NativeMethods.bridgey_guest_answer(_handle, transfer, accept ? (byte)1 : (byte)0, all ? (byte)1 : (byte)0));

    public void AcceptAllFromGuest(string deviceId, bool on) => Check(NativeMethods.bridgey_guest_accept_all(_handle, deviceId, on ? (byte)1 : (byte)0));

    public ulong SendGuestText(string deviceId, string text)
    {
        ulong request;
        Check(NativeMethods.bridgey_guest_send_text(_handle, deviceId, text, &request));
        return request;
    }

    public void CancelPairing(ulong pairing) => Check(NativeMethods.bridgey_pair_cancel(_handle, pairing));

    public string Invite(string command) =>
        TakeString(NativeMethods.bridgey_invite(_handle, command)) ?? throw new BridgeyException(BridgeyException.Stopped);

    public void Forget(string deviceId) => Check(NativeMethods.bridgey_forget(_handle, deviceId));

    public ulong SendClipboard(string deviceId, string text)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        ulong request;
        fixed (byte* data = bytes)
        {
            // A pointer is needed even for empty text; the library refuses empty text itself.
            byte empty = 0;
            Check(NativeMethods.bridgey_send_clipboard(_handle, deviceId, bytes.Length == 0 ? &empty : data, (nuint)bytes.Length, &request));
        }
        return request;
    }

    public ulong Ping(string deviceId)
    {
        ulong request;
        Check(NativeMethods.bridgey_ping(_handle, deviceId, &request));
        return request;
    }

    public void SetFeature(string? deviceId, string key, bool on) => Check(NativeMethods.bridgey_set_feature(_handle, deviceId, key, on ? (byte)1 : (byte)0));

    public void AddDiscovered(string? deviceId, string? name, string? platform, string host, ushort port) =>
        Check(NativeMethods.bridgey_add_discovered(_handle, deviceId, name, platform, host, port));

    public void NetworkChanged() => Check(NativeMethods.bridgey_network_changed(_handle));

    public void SetReceiveDir(string? folder) => Check(NativeMethods.bridgey_set_receive_dir(_handle, folder));

    public ulong SendFile(string deviceId, string path)
    {
        ulong transfer;
        Check(NativeMethods.bridgey_send_file(_handle, deviceId, path, null, null, &transfer));
        Transfers.Sent(transfer, deviceId, path);
        return transfer;
    }

    public void RetryTransfer(ulong request) => Check(NativeMethods.bridgey_retry_file(_handle, request));

    public void CancelTransfer(ulong request) => Check(NativeMethods.bridgey_cancel_file(_handle, request));

    /// <summary>Every transfer this client has seen, built from the library's file events.</summary>
    internal TransferTracker Transfers { get; } = new();

    public void SetBattery(int? level, bool charging) => Check(NativeMethods.bridgey_set_battery(_handle, level ?? -1, charging ? (byte)1 : (byte)0));

    public void Find(string deviceId, bool ring) => Check(NativeMethods.bridgey_find(_handle, deviceId, ring ? (byte)1 : (byte)0));

    public void FindStopped(string deviceId) => Check(NativeMethods.bridgey_find_stopped(_handle, deviceId));

    public void DismissNotification(string deviceId, string notificationId) => Check(NativeMethods.bridgey_notification_dismiss(_handle, deviceId, notificationId));

    public void NotificationAction(string deviceId, string notificationId, string token, string? reply) =>
        Check(NativeMethods.bridgey_notification_action(_handle, deviceId, notificationId, token, reply));

    public void SetCodes(bool sms, bool email) => Check(NativeMethods.bridgey_set_codes(_handle, sms ? (byte)1 : (byte)0, email ? (byte)1 : (byte)0));

    public void CodesLinkRequest(string deviceId) => Check(NativeMethods.bridgey_codes_link_request(_handle, deviceId));

    public void CodesAdvertiseResult(string deviceId, string serviceUuid, bool ok, string? reason) =>
        Check(NativeMethods.bridgey_codes_advertise_result(_handle, deviceId, serviceUuid, ok ? (byte)1 : (byte)0, reason));

    public void SetPresence(PresenceState state, uint idleSeconds) => Check(NativeMethods.bridgey_set_presence(_handle, (int)state, idleSeconds));

    public ulong SendLink(string deviceId, string url)
    {
        ulong request;
        Check(NativeMethods.bridgey_send_link(_handle, deviceId, url, &request));
        return request;
    }


    public void SetLinksOpen(bool on) => Check(NativeMethods.bridgey_set_links_open(_handle, on ? (byte)1 : (byte)0));

    public void MediaResult(string deviceId, string requestId, bool accepted) => Check(NativeMethods.bridgey_media_result(_handle, deviceId, requestId, accepted ? (byte)1 : (byte)0));

    public void SetMediaState(string? json) => Check(NativeMethods.bridgey_set_media_state(_handle, json));

    public void SetConnect(bool on, string? controlUrl) => Check(NativeMethods.bridgey_set_connect(_handle, on ? (byte)1 : (byte)0, controlUrl));

    public string Phone(PhoneArea area, string deviceId, string command) =>
        TakeString(NativeMethods.bridgey_phone(_handle, (uint)area, deviceId, command)) ?? throw new BridgeyException(BridgeyException.Stopped);

    public int ScreenFrame(ulong stream, uint timeoutMs, byte[] buffer, out int length, out long captureMicros, out uint flags)
    {
        nuint len;
        long capture;
        uint f;
        int rc;
        fixed (byte* data = buffer) rc = NativeMethods.bridgey_screen_frame(_handle, stream, timeoutMs, data, (nuint)buffer.Length, &len, &capture, &f);
        length = (int)len;
        captureMicros = capture;
        flags = f;
        return rc;
    }

    /// <summary>Fast transfers with peers that show them; off sends JSON chunks (a test setting).</summary>
    public void SetFastTransfers(bool on) => Check(NativeMethods.bridgey_set_fast_transfers(_handle, on ? (byte)1 : (byte)0));

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        NativeMethods.bridgey_client_stop(_handle);
        _pump.Join(TimeSpan.FromSeconds(5));
        NativeMethods.bridgey_client_free(_handle);
        _store.Free();
    }
}

/// <summary>
/// Folds FileIncoming, FileProgress, FileDone and FileFailed into one <see cref="TransferInfo"/> per transfer, with a
/// state, the name and size from the first event that has them, and a smoothed rate (bytes per second).
/// </summary>
public sealed class TransferTracker
{
    private readonly Dictionary<ulong, (TransferInfo Info, long Ticks)> _all = new();
    private readonly object _gate = new();

    /// <summary>A file this end queued: its row starts out waiting.</summary>
    public void Sent(ulong transfer, string deviceId, string path)
    {
        long size = 0;
        try { size = new FileInfo(path).Length; }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
        lock (_gate) _all[transfer] = (new TransferInfo { Request = transfer, DeviceId = deviceId, Direction = "send", Name = System.IO.Path.GetFileName(path), Total = size, State = "queued", Path = path }, System.Diagnostics.Stopwatch.GetTimestamp());
    }

    /// <summary>The Transfer event for a file event, or null for any other event.</summary>
    public BridgeyEvent? Fold(BridgeyEvent e)
    {
        if (e.Kind is not (BridgeyEventKind.FileIncoming or BridgeyEventKind.FileProgress or BridgeyEventKind.FileDone or BridgeyEventKind.FileFailed)) return null;
        TransferInfo info;
        lock (_gate)
        {
            var now = System.Diagnostics.Stopwatch.GetTimestamp();
            var incoming = e.Status == 1;
            if (!_all.TryGetValue(e.Id, out var entry))
                entry = (new TransferInfo { Request = e.Id, DeviceId = e.DeviceId ?? "", Direction = incoming ? "receive" : "send" }, now);
            info = entry.Info;
            if (!string.IsNullOrEmpty(e.Name)) info.Name = e.Name;
            if (e.Total > 0) info.Total = (long)e.Total;
            switch (e.Kind)
            {
                case BridgeyEventKind.FileIncoming:
                    info.State = "receiving";
                    info.Direction = "receive";
                    break;
                case BridgeyEventKind.FileProgress:
                    var seconds = (now - entry.Ticks) / (double)System.Diagnostics.Stopwatch.Frequency;
                    var delta = (long)e.Bytes - info.Bytes;
                    if (seconds > 0 && delta > 0)
                    {
                        var rate = delta / seconds;
                        info.Rate = info.Rate == 0 ? (long)rate : (long)(info.Rate * 0.6 + rate * 0.4);
                    }
                    info.Bytes = (long)e.Bytes;
                    info.State = incoming ? "receiving" : e.Bytes == 0 ? "offered" : "sending";
                    entry.Ticks = now;
                    break;
                case BridgeyEventKind.FileDone:
                    info.State = "done";
                    info.Bytes = info.Total = (long)e.Total;
                    if (incoming) info.Path = e.Text;
                    break;
                case BridgeyEventKind.FileFailed:
                    info.Reason = e.Text;
                    info.State = e.Text switch
                    {
                        "cancelled" or "cancelled_remote" or "declined" or "declined_remote" or "not_answered" or "guest_ended" => "cancelled",
                        "rejected" => "rejected",
                        "interrupted" or "stopped" or "not_connected" => "interrupted",
                        "waiting" => "waiting",
                        _ => "failed",
                    };
                    break;
            }
            _all[e.Id] = (info, entry.Ticks);
        }
        return new BridgeyEvent(BridgeyEventKind.Transfer, (int)info.StateValue, e.Id, info.DeviceId, info.Name, JsonSerializer.Serialize(info, BridgeyJson.Default.TransferInfo), null, (ulong)info.Bytes, (ulong)info.Total);
    }
}

/// <summary>bridgey_snapshot's JSON (rust/client/src/client.rs, <c>snapshot</c>).</summary>
public sealed class Snapshot
{
    public string DeviceId { get; set; } = "";
    public string Name { get; set; } = "";
    public string Platform { get; set; } = "";
    public int Port { get; set; }
    public int AllowPairingSeconds { get; set; }
    public Dictionary<string, bool> Defaults { get; set; } = new();
    public List<SnapshotDevice> Devices { get; set; } = new();
    public List<SnapshotNearby> Nearby { get; set; } = new();
    public string? ReceiveDir { get; set; }
    public List<TransferInfo> Transfers { get; set; } = new();
    public List<SnapshotWaiting> Waiting { get; set; } = new();
    public SnapshotConnect? Connect { get; set; }
    public SnapshotInvite? Invite { get; set; }
}

public sealed class SnapshotConnect
{
    public string State { get; set; } = "off";
    public List<string> Online { get; set; } = new();
    public int Tunnels { get; set; }
}

public sealed class SnapshotBattery
{
    public int Level { get; set; }
    public bool Charging { get; set; }
}

/// <summary>A Transfer event's JSON, as <see cref="TransferTracker"/> builds it.</summary>
public sealed class TransferInfo
{
    public ulong Request { get; set; }
    public string TransferId { get; set; } = "";
    public string DeviceId { get; set; } = "";
    public string Direction { get; set; } = "send";
    public string Name { get; set; } = "";
    public long Bytes { get; set; }
    public long Total { get; set; }
    public string State { get; set; } = "queued";
    public string? Path { get; set; }
    public string? Reason { get; set; }
    public long Rate { get; set; }

    public bool Incoming => Direction == "receive";

    [JsonIgnore]
    public TransferState StateValue => State switch
    {
        "queued" => TransferState.Queued,
        "offered" => TransferState.Offered,
        "sending" => TransferState.Sending,
        "receiving" => TransferState.Receiving,
        "done" => TransferState.Done,
        "rejected" => TransferState.Rejected,
        "cancelled" => TransferState.Cancelled,
        "interrupted" => TransferState.Interrupted,
        "waiting" => TransferState.Waiting,
        _ => TransferState.Failed,
    };

    public static TransferInfo? Parse(string? json)
    {
        if (string.IsNullOrEmpty(json)) return null;
        try { return JsonSerializer.Deserialize(json, BridgeyJson.Default.TransferInfo); }
        catch (JsonException) { return null; }
    }
}

public sealed class SnapshotDevice
{
    public string DeviceId { get; set; } = "";
    public string Name { get; set; } = "";
    public string? Platform { get; set; }
    public bool Connected { get; set; }
    public long PairedAtMs { get; set; }
    public long? LastConnectedMs { get; set; }
    public Dictionary<string, bool> Local { get; set; } = new();
    public Dictionary<string, bool>? Remote { get; set; }
    public SnapshotBattery? Battery { get; set; }
    public bool Ringing { get; set; }
    /// <summary>Connect away from home is set up with this device.</summary>
    public bool Away { get; set; }
    /// <summary>"invite" for a device paired by an invite.</summary>
    public string? PairedBy { get; set; }
    /// <summary>False while everything is off for a device paired by an invite.</summary>
    public bool UsualFeatures { get; set; } = true;
    /// <summary>Null for a permanent device.</summary>
    public SnapshotGuest? Guest { get; set; }
    /// <summary>"all" on the person's list, "device" approved for this PC only, else null.</summary>
    public string? AccountScope { get; set; }
}

/// <summary>A file that was cut off and goes on by itself.</summary>
public sealed class SnapshotWaiting
{
    public ulong Transfer { get; set; }
    public string DeviceId { get; set; } = "";
    public string Name { get; set; } = "";
    public long Size { get; set; }
}

/// <summary>The invite made or being joined on this PC: never its link.</summary>
public sealed class SnapshotInvite
{
    public ulong Id { get; set; }
    public string? Name { get; set; }
    public string? Platform { get; set; }
}

/// <summary>A guest link: how long is left, and whether this PC chose it (then it offers Extend and Accept all).</summary>
public sealed class SnapshotGuest
{
    public long SecondsLeft { get; set; }
    public bool Ending { get; set; }
    public bool Own { get; set; }
    public bool AcceptAll { get; set; }
}

public sealed class SnapshotNearby
{
    public string? DeviceId { get; set; }
    public string Name { get; set; } = "";
    public string? Platform { get; set; }
    public string? Host { get; set; }
    public int? Port { get; set; }
    public bool Trusted { get; set; }
}

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(Snapshot))]
[JsonSerializable(typeof(Dictionary<string, bool>))]
[JsonSerializable(typeof(TransferInfo))]
[JsonSerializable(typeof(PhoneNotification))]
[JsonSerializable(typeof(List<StoredNotification>))]
[JsonSerializable(typeof(List<string>))]
[JsonSerializable(typeof(MediaState))]
internal sealed partial class BridgeyJson : JsonSerializerContext;

/// <summary>A Notification event's JSON (rust/client/src/notifications.rs, <c>Notification::to_json</c>).</summary>
public sealed class PhoneNotification
{
    public string PackageName { get; set; } = "";
    public string ApplicationName { get; set; } = "";
    public string NotificationId { get; set; } = "";
    public string Title { get; set; } = "";
    public string Text { get; set; } = "";
    public long Timestamp { get; set; }
    public string? Icon { get; set; }
    public string? CallType { get; set; }
    public List<PhoneAction> Actions { get; set; } = new();
    public bool Quiet { get; set; }
    public bool Redacted { get; set; }
    public FoundCode? Code { get; set; }
    /// <summary>Text messages: the phone answers this SMS notification through an sms send with its ID.</summary>
    public bool SmsReply { get; set; }
    /// <summary>Text messages: the conversation the newest message belongs to.</summary>
    public long? SmsThreadId { get; set; }

    public static PhoneNotification? Parse(string? json)
    {
        if (string.IsNullOrEmpty(json)) return null;
        try { return JsonSerializer.Deserialize(json, BridgeyJson.Default.PhoneNotification); }
        catch (JsonException) { return null; }
    }
}

public sealed class PhoneAction
{
    public string Token { get; set; } = "";
    public string Title { get; set; } = "";
    public bool AllowsReply { get; set; }
}

public sealed class FoundCode
{
    public string Code { get; set; } = "";
    public string Service { get; set; } = "";
    public string Channel { get; set; } = "sms";
}

/// <summary>This PC's player, for media.state (rust/client/src/quick.rs bounds every field).</summary>
public sealed class MediaState
{
    public string Player { get; set; } = "";
    public string Title { get; set; } = "";
    public string Artist { get; set; } = "";
    public bool Playing { get; set; }
    public long Position { get; set; }
    public long Duration { get; set; }
    public int Volume { get; set; }
    public List<string> Controls { get; set; } = new();
    public string Detail { get; set; } = "";
    public string? Artwork { get; set; }

    public string ToJson() => JsonSerializer.Serialize(this, BridgeyJson.Default.MediaState);
}

/// <summary>One row of the notification history file (no codes and no icons are kept).</summary>
public sealed class StoredNotification
{
    public string DeviceId { get; set; } = "";
    public string DeviceName { get; set; } = "";
    public string PackageName { get; set; } = "";
    public string ApplicationName { get; set; } = "";
    public string NotificationId { get; set; } = "";
    public string Title { get; set; } = "";
    public string Text { get; set; } = "";
    public long Timestamp { get; set; }
    public long ReceivedAt { get; set; }

    public static string Serialize(List<StoredNotification> items) => JsonSerializer.Serialize(items, BridgeyJson.Default.ListStoredNotification);

    public static List<StoredNotification> Deserialize(string json)
    {
        try { return JsonSerializer.Deserialize(json, BridgeyJson.Default.ListStoredNotification) ?? new(); }
        catch (JsonException) { return new(); }
    }
}
