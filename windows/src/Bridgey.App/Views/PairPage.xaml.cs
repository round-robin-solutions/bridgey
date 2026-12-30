using Bridgey.Platform;
using Bridgey.ViewModels;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;

namespace Bridgey.Views;

public sealed partial class PairPage : UserControl
{
    public PairingViewModel Pairing => App.Model.Pairing;

    public PairPage()
    {
        InitializeComponent();
        foreach (var panel in new UIElement[] { ChoosePanel, InvitePanel, BusyPanel, CodePanel, DonePanel, FailedPanel }) Motion.ShowHide(panel);
        Pairing.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(PairingViewModel.InviteRows)) DrawInvite();
        };
    }

    /// <summary>The QR code as one path, with the four quiet modules a scanner needs.</summary>
    private void DrawInvite()
    {
        InviteCode.Children.Clear();
        var rows = Pairing.InviteRows;
        if (rows.Count == 0) return;
        var module = InviteCode.Width / (rows.Count + 8);
        var dark = new GeometryGroup { FillRule = FillRule.Nonzero };
        for (var y = 0; y < rows.Count; y++)
        {
            for (var x = 0; x < rows[y].Length; x++)
            {
                if (rows[y][x] != '1') continue;
                dark.Children.Add(new RectangleGeometry { Rect = new Windows.Foundation.Rect((x + 4) * module, (y + 4) * module, module + 0.3, module + 0.3) });
            }
        }
        InviteCode.Children.Add(new Microsoft.UI.Xaml.Shapes.Path { Data = dark, Fill = new SolidColorBrush(Microsoft.UI.Colors.Black) });
    }

    private void OnMakeInvite(object sender, RoutedEventArgs e) => Pairing.MakeInvite();

    private void OnUseInvite(object sender, RoutedEventArgs e) => Pairing.UseInvite();

    /// <summary>Kept out of clipboard history and other PCs: the link is the invite.</summary>
    private void OnCopyInvite(object sender, RoutedEventArgs e)
    {
        var data = new Windows.ApplicationModel.DataTransfer.DataPackage();
        data.SetText(Pairing.InviteLink);
        Windows.ApplicationModel.DataTransfer.Clipboard.SetContentWithOptions(
            data, new Windows.ApplicationModel.DataTransfer.ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false });
    }

    private void OnPairByAddress(object sender, RoutedEventArgs e) => Pairing.PairByAddress();

    private void OnAddressKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key != Windows.System.VirtualKey.Enter || !Pairing.CanPairByAddress) return;
        Pairing.PairByAddress();
        e.Handled = true;
    }

    private void OnCancel(object sender, RoutedEventArgs e) => Pairing.Cancel();

    private void OnConfirm(object sender, RoutedEventArgs e) => Pairing.Confirm();

    private void OnReject(object sender, RoutedEventArgs e) => Pairing.Reject();

    private void OnAgain(object sender, RoutedEventArgs e) => Pairing.Reset();

    private void OnHome(object sender, RoutedEventArgs e)
    {
        Pairing.Reset();
        App.Instance.Home();
    }
}
