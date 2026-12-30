using Bridgey.Platform;
using Bridgey.ViewModels;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;

namespace Bridgey.Views;

/// <summary>
/// Settings > Account: turning it on, one panel for every step (AccountCard), and the list of devices once it is on.
/// </summary>
public sealed partial class AccountView : UserControl
{
    public AccountViewModel Account => App.Model.Account;

    public AccountView()
    {
        InitializeComponent();
        foreach (var panel in new UIElement[] { TurnOnPanel, CardPanel, ManagePanel, FormError, CardError }) Motion.ShowHide(panel);
        // Shown each time Settings opens on this section, or comes back to it.
        RegisterPropertyChangedCallback(VisibilityProperty, (_, _) =>
        {
            if (Visibility == Visibility.Visible) Account.Opened();
        });
        Loaded += (_, _) =>
        {
            if (Visibility == Visibility.Visible) Account.Opened();
        };
        // The next step takes the keyboard, and a screen reader starts at its title.
        var shown = Account.Card;
        Account.PropertyChanged += (_, _) =>
        {
            if (ReferenceEquals(shown, Account.Card)) return;
            shown = Account.Card;
            if (!Account.ShowsCard) return;
            Motion.Enter(CardPanel, rise: 8, milliseconds: 180);
            // Nothing is answered by the next key: the keyboard leaves the buttons for the page.
            IsTabStop = shown.Careful;
            if (shown.Careful)
            {
                AutomationProperties.SetName(this, $"{shown.Title} {shown.Text}");
                Focus(FocusState.Programmatic);
                return;
            }
            DispatcherQueue.TryEnqueue(() =>
            {
                Control target = shown.HasSecretField ? CardSecret : shown.HasPlainField ? CardField : shown.HasPrimary ? CardPrimary : CardSecondary;
                target.Focus(FocusState.Programmatic);
            });
        };
    }

    private static bool IsEnter(KeyRoutedEventArgs e) => e.Key == Windows.System.VirtualKey.Enter && (e.Handled = true);

    private void OnPasswordKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (!IsEnter(e)) return;
        if (Account.CanCreate) Account.Create();
        else Account.SignIn();
    }

    private void OnFieldKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (IsEnter(e)) Account.Primary();
    }

    private void OnNoticeClosed(InfoBar sender, object args) => (sender.Tag as AccountNotice)?.Close();

    // Buttons.
    private void OnGoogle(object sender, RoutedEventArgs e) => Account.Google();
    private void OnTailscale(object sender, RoutedEventArgs e) => Account.ContinueWithTailscale();
    private void OnCreate(object sender, RoutedEventArgs e) => Account.Create();
    private void OnSignIn(object sender, RoutedEventArgs e) => Account.SignIn();
    private void OnHaveAccount(object sender, RoutedEventArgs e) => Account.SignInAgain();
    private void OnForgot(object sender, RoutedEventArgs e) => Account.ForgotPassword();
    private void OnBack(object sender, RoutedEventArgs e) => Account.Back();
    private void OnContinueSignedIn(object sender, RoutedEventArgs e) => Account.ContinueSignedIn();
    private void OnUseAnother(object sender, RoutedEventArgs e) => Account.UseAnother();
    private void OnWhatWeStore(object sender, RoutedEventArgs e) => Account.WhatWeStore();
    private void OnPrimary(object sender, RoutedEventArgs e) => Account.Primary();
    private void OnSecondary(object sender, RoutedEventArgs e) => Account.CancelRunning();
    private void OnLink(object sender, RoutedEventArgs e) => Account.Link();
    private void OnCopyKey(object sender, RoutedEventArgs e) => Account.CopyKey();
    private void OnSaveKey(object sender, RoutedEventArgs e) => Account.SaveKey();
    private void OnNewKey(object sender, RoutedEventArgs e) => Account.NewKey();
    private void OnSaveCopy(object sender, RoutedEventArgs e) => Account.SaveCopy();
    private void OnSignOut(object sender, RoutedEventArgs e) => Account.SignOut();
    private void OnLeave(object sender, RoutedEventArgs e) => Account.Leave();
    private void OnDelete(object sender, RoutedEventArgs e) => Account.Delete();
}
