using Bridgey.ViewModels;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Bridgey.Views;

/// <summary>First run: name this PC, choose whether Bridgey starts at sign-in, then pair.</summary>
public sealed partial class SetupPage : UserControl
{
    public SettingsViewModel Settings => App.Model.Settings;

    public SetupPage()
    {
        InitializeComponent();
        if (!App.Model.Account.Enabled) RestoreLink.Visibility = Visibility.Collapsed;
    }

    private void OnContinue(object sender, RoutedEventArgs e)
    {
        if (!string.IsNullOrWhiteSpace(NameBox.Text)) Settings.DeviceName = NameBox.Text;
        App.Instance.FinishSetup();
    }

    /// <summary>Someone who used Bridgey before: the Account page, ready to join their devices.</summary>
    private void OnRestore(object sender, RoutedEventArgs e)
    {
        OnContinue(sender, e);
        App.Model.Account.Restore();
        App.Instance.Window?.OpenSettings("account");
    }
}
