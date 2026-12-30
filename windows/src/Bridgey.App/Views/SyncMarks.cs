using Bridgey.ViewModels;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Bridgey.Views;

/// <summary>
/// A small mark beside a setting's switch while another device has a different value. A click on it, or the context menu of the
/// row, shows what each device has, Apply to all and Only on this PC. Switches name their shared setting in Tag.
/// </summary>
internal sealed class SyncMarks
{
    private readonly SettingsSyncViewModel _sync;
    private readonly List<(string Key, Button Mark)> _marks = new();

    public SyncMarks(SettingsSyncViewModel sync, IEnumerable<FrameworkElement> sections)
    {
        _sync = sync;
        foreach (var section in sections) Attach(section);
        sync.Changed += Refresh;
        Refresh();
    }

    private void Attach(UIElement element)
    {
        switch (element)
        {
            case Border border when border.Child is not null:
                Attach(border.Child);
                break;
            case Grid grid when grid.Children.OfType<ToggleSwitch>().FirstOrDefault(t => t.Tag is string) is { } toggle:
                Add(grid, toggle, (string)toggle.Tag);
                break;
            case Panel panel:
                foreach (var child in panel.Children) Attach(child);
                break;
        }
    }

    private void Add(Grid row, ToggleSwitch toggle, string key)
    {
        var mark = new Button
        {
            Content = new FontIcon { Glyph = "\uE895", FontSize = 14 },
            Background = new Microsoft.UI.Xaml.Media.SolidColorBrush(Microsoft.UI.Colors.Transparent),
            BorderThickness = new Thickness(0),
            Padding = new Thickness(8),
            VerticalAlignment = VerticalAlignment.Center,
            Visibility = Visibility.Collapsed,
        };
        AutomationProperties.SetName(mark, "On your devices");
        ToolTipService.SetToolTip(mark, "On your devices");
        row.ColumnDefinitions.Insert(1, new ColumnDefinition { Width = GridLength.Auto });
        Grid.SetColumn(mark, 1);
        Grid.SetColumn(toggle, 2);
        row.Children.Add(mark);
        mark.Click += (_, _) => Choices(key).ShowAt(mark);
        row.ContextRequested += (_, e) =>
        {
            Choices(key).ShowAt(toggle);
            e.Handled = true;
        };
        _marks.Add((key, mark));
    }

    private void Refresh()
    {
        foreach (var (key, mark) in _marks) mark.Visibility = _sync.Row(key).Differs ? Visibility.Visible : Visibility.Collapsed;
    }

    private MenuFlyout Choices(string key)
    {
        var row = _sync.Row(key);
        var menu = new MenuFlyout();
        if (row.Differs)
        {
            foreach (var (name, value) in row.There.Prepend(("This PC", row.Here)))
                menu.Items.Add(new MenuFlyoutItem { Text = $"{name}: {(value ? "On" : "Off")}", IsEnabled = false });
            menu.Items.Add(new MenuFlyoutSeparator());
            var all = new MenuFlyoutItem { Text = "Apply to all" };
            all.Click += (_, _) => _sync.ApplyToAll(key);
            menu.Items.Add(all);
        }
        var only = new ToggleMenuFlyoutItem { Text = "Only on this PC", IsChecked = row.Pinned };
        only.Click += (_, _) => _sync.Pin(key, only.IsChecked);
        menu.Items.Add(only);
        return menu;
    }
}
