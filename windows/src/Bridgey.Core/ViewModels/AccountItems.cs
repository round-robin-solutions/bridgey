namespace Bridgey.ViewModels;

/// <summary>A device on the Account page: on the list, or paired with this PC only.</summary>
public sealed partial class AccountDevice(string id, string name, string detail, string glyph, Action? remove, string add, Action? addRun)
{
    public string Id { get; } = id;
    public string Name { get; } = name;
    public string Detail { get; } = detail;
    public string Glyph { get; } = glyph;
    public bool CanRemove => remove is not null;
    public string RemoveLabel => $"Remove {Name}";
    /// <summary>"Add", "Trust on all my devices", or for a second device with another one's ID to remove who added it.</summary>
    public string AddText { get; } = add;
    public string AddLabel => $"{AddText}: {Name}";
    public bool CanAdd => addRun is not null;

    public void Remove() => remove?.Invoke();
    public void Add() => addRun?.Invoke();
}

/// <summary>Something about the account that needs the person, with at most one action.</summary>
public sealed partial class AccountNotice(string text, string button, Action? run, Action? close = null)
{
    public string Text { get; } = text;
    public string Button { get; } = button;
    public bool HasButton => run is not null;
    public bool CanClose => close is not null;
    public void Run() => run?.Invoke();
    public void Close() => close?.Invoke();
}

/// <summary>A device nearby to pair with while this PC waits, or one of the paired devices to add.</summary>
public sealed partial class AccountPick(string name, string glyph, Action? run, string deviceId = "") : ObservableObject
{
    private bool _chosen = true;

    public string Name { get; } = name;
    public string Glyph { get; } = glyph;
    public string DeviceId { get; } = deviceId;
    /// <summary>Who added it and when, under its name: what tells two devices of one name apart.</summary>
    public string Detail { get; set; } = "";
    public bool HasDetail => Detail.Length > 0;
    /// <summary>False for a device that only claims to be another one: shown, and never ticked.</summary>
    public bool CanChoose { get; set; } = true;
    public void Toggle() => Chosen = !Chosen;
    public bool Chosen
    {
        get => _chosen;
        set => Set(ref _chosen, value);
    }

    public void Run() => run?.Invoke();
}

/// <summary>
/// One step of an account flow: a question or a form with at most one field, and its buttons. Every step is drawn by
/// the same panel, so none of them is without its Cancel, its error or its waiting state. The lists are List&lt;T&gt; and the
/// setters plain because the panel binds to them: NativeAOT shows a list behind an interface empty.
/// </summary>
public sealed partial class AccountCard : ObservableObject
{
    public static readonly AccountCard None = new();

    private string _value = "";
    private string _error = "";
    private bool _working;
    private int _scope;
    private List<AccountPick> _nearby = [];

    public string Title { get; set; } = "";
    public string Text { get; set; } = "";
    /// <summary>The six digits as "482 913".</summary>
    public string Code { get; set; } = "";
    /// <summary>Waiting for something elsewhere.</summary>
    public bool Busy { get; set; }
    /// <summary>Plain lines, such as the devices that come back.</summary>
    public List<string> Lines { get; set; } = [];
    /// <summary>The recovery key's seven groups.</summary>
    public List<string> Key { get; set; } = [];
    /// <summary>Paired devices to add, each with a tick.</summary>
    public List<AccountPick> Choices { get; set; } = [];
    /// <summary>All my devices, or Only this PC.</summary>
    public bool AsksScope { get; set; }
    public string Field { get; set; } = "";
    public bool Secret { get; set; }
    /// <summary>Answered only on purpose: it waits among the notices until it is opened, and no button takes the keyboard by itself.</summary>
    public bool Careful { get; set; }
    public string Primary { get; set; } = "";
    public string Secondary { get; set; } = "";
    public string Link { get; set; } = "";
    public Func<AccountCard, Task>? OnPrimary { get; set; }
    public Func<AccountCard, Task>? OnSecondary { get; set; }
    public Func<AccountCard, Task>? OnLink { get; set; }

    public bool HasText => Text.Length > 0;
    public bool HasCode => Code.Length > 0;
    public bool HasLines => Lines.Count > 0;
    public bool HasKey => Key.Count > 0;
    public bool HasChoices => Choices.Count > 0;
    public bool HasField => Field.Length > 0;
    public bool HasPlainField => HasField && !Secret;
    public bool HasSecretField => HasField && Secret;
    public bool HasPrimary => Primary.Length > 0;
    public bool HasSecondary => Secondary.Length > 0;
    public bool HasLink => Link.Length > 0;
    public bool HasError => _error.Length > 0;
    public bool HasNearby => _nearby.Count > 0;
    public bool Spins => Busy || _working;
    public bool Ready => !_working;

    /// <summary>What is typed in the field.</summary>
    public string Value
    {
        get => _value;
        set
        {
            if (Set(ref _value, value ?? "")) Error = "";
        }
    }

    public string Error
    {
        get => _error;
        set
        {
            if (Set(ref _error, value)) Raise(nameof(HasError));
        }
    }

    public bool Working
    {
        get => _working;
        set
        {
            if (!Set(ref _working, value)) return;
            Raise(nameof(Spins));
            Raise(nameof(Ready));
        }
    }

    /// <summary>0 All my devices, 1 Only this PC.</summary>
    public int Scope
    {
        get => _scope;
        set => Set(ref _scope, value);
    }

    public List<AccountPick> Nearby
    {
        get => _nearby;
        set
        {
            if (Set(ref _nearby, value)) Raise(nameof(HasNearby));
        }
    }
}
