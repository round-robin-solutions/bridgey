import Foundation
/// The status lines Pairing and QuickActions set ("Ping delivered", "Saved photo.jpg to Downloads") in the app's language,
/// at the point they are shown: the menu bar panel, the Send sheet, the Tray and the Transfers window. The English text
/// stays the value inside, because TransfersModel reads words such as "cancelled" from it to choose a chip and reason.
enum StatusText {
    static func localized(_ status: String) -> String {
        if let key = exact[status] { return L10n.text(key, fallback: status) }
        for pattern in patterns {
            guard let match = pattern.regex.firstMatch(in: status, range: NSRange(status.startIndex..., in: status)) else { continue }
            let values: [CVarArg] = (1..<match.numberOfRanges).compactMap { index in
                Range(match.range(at: index), in: status).map { String(status[$0]) }
            }
            return String(format: L10n.text(pattern.key, fallback: pattern.fallback), arguments: values)
        }
        return status
    }

    private struct Pattern {
        let key: String
        let regex: NSRegularExpression
        let fallback: String
    }
    private static let exact: [String: String] = [
        "Transfer cancelled": "status.transferCancelled",
        "File transfer is turned off on one of your devices": "status.filesOffSomewhere",
        "File transfer failed": "status.fileFailed",
        "Transfer interrupted; reconnect to retry": "status.transferInterrupted",
        "Not connected, so the file was not sent": "status.fileNotConnected",
        "Folders aren\u{2019}t sent yet": "status.foldersNotYet",
        "File verification failed": "status.verificationFailed",
        "File transfer interrupted": "status.fileInterrupted",
        "Encryption failed": "status.encryptionFailed",
        "Copy a valid http or https link first": "status.copyLink",
        "Clipboard is turned off on one of your devices": "status.clipboardOffSomewhere",
        "Clipboard exceeds 32 KiB. Send large text or diagnostics as a file.": "status.clipboardTooBig",
        "Your phone is not connected": "status.androidNotConnected",
        "No device is connected": "status.noDeviceConnected",
        "Web links are unavailable on one of your devices": "status.linksOffSomewhere",
        "Waiting for your phone to connect\u{2026}": "status.waitingAndroidConnection",
        "Sending link\u{2026}": "status.sendingLink",
        "Sending call request\u{2026}": "status.sendingCall",
        "Reconnect before retrying": "status.reconnectFirst",
        "Ping requires Bridgey 0.6 on both devices": "status.pingNeedsVersion",
        "Ping delivered": "status.pingDelivered",
        "Ping could not be encrypted": "status.pingEncryption",
        "Phone link does not contain a valid number": "status.linkNoNumber",
        "Not enough free space on this Mac": "status.macSpace",
        "Not connected, so the link was not sent": "status.linkNotConnected",
        "Link received": "status.linkReceived",
        "Link opened": "status.linkOpened",
        "Link delivered; it opens when tapped on the other device": "status.linkDelivered",
        "Link declined; check settings or dismiss the previous link": "status.linkDeclined",
        "Could not read the selected file": "status.fileUnreadable",
        FileLimits.changedStatus: "status.fileChanged",
        "Could not prepare the selected file": "status.filePrepare",
        "Could not prepare the clipboard": "status.clipboardPrepare",
        "Could not open your browser": "status.browserFailed",
        "Copy a phone number first": "status.copyNumber",
        "Clipboard is over 32 KiB, so it was not sent automatically": "status.clipboardNotAuto",
        "Clipboard is empty or unavailable": "status.clipboardEmpty",
        "Clipboard does not contain a valid phone number": "status.clipboardNoNumber",
        "Calls are turned off or require Bridgey alpha.5 on both devices": "status.callsUnavailable",
        "Your phone did not connect in time": "status.androidLate",
        "The other device did not confirm delivery": "status.linkNotConfirmed",
    ]

    // Most specific first: "Sending x: detail" before "Sending x…".
    private static let patterns: [Pattern] = [
        ("status.receivingDetail", #"^Receiving (.+): ([^:]+)$"#, "Receiving %1$@: %2$@"),
        ("status.sendingDetail", #"^Sending (.+): ([^:]+)$"#, "Sending %1$@: %2$@"),
        ("status.sending", #"^Sending (.+)…$"#, "Sending %@\u{2026}"),
        ("status.preparing", #"^Preparing (.+)…$"#, "Preparing %@\u{2026}"),
        ("status.verifying", #"^Verifying (.+) on (.+)…$"#, "Verifying %1$@ on %2$@\u{2026}"),
        ("transfers.continuing", #"^Continuing from (.+)$"#, "Continuing from %@"),
        ("status.waitingAndroid", #"^Waiting for (.+)…$"#, "Waiting for %@\u{2026}"),
        ("status.pinging", #"^Pinging (.+)…$"#, "Pinging %@\u{2026}"),
        ("status.saved", #"^Saved (.+) to (.+)$"#, "Saved %1$@ to %2$@"),
        ("status.cancelledBusy", #"^Transfer cancelled: (.+) was busy with other files$"#, "Transfer cancelled: %@ was busy with other files"),
        ("status.cancelledByAndroid", #"^Transfer cancelled by (.+)$"#, "Transfer cancelled by %@"),
        ("status.peerSpace", #"^Not enough free space on (.+)$"#, "Not enough free space on %@"),
        ("status.savedOnAndroid", #"^(.+) saved on (.+)$"#, "%1$@ saved on %2$@"),
        ("status.callStarted", #"^Call started on (.+)$"#, "Call started on %@"),
        ("status.confirmCall", #"^Confirm the call from the notification on (.+)$"#, "Confirm the call from the notification on %@"),
        ("status.callRejected", #"^(.+) rejected the call request$"#, "%@ rejected the call request"),
        ("status.callNotConfirmed", #"^(.+) did not confirm the call request$"#, "%@ did not confirm the call request"),
        ("status.pingNoAnswer", #"^(.+) did not acknowledge the ping$"#, "%@ did not acknowledge the ping"),
        ("status.pingFrom", #"^Ping from (.+)$"#, "Ping from %@"),
        ("status.clipFrom", #"^This clip came from (.+)$"#, "This clip came from %@"),
        ("status.filesOffOn", #"^File transfer is turned off on (.+)$"#, "Files is turned off on %@"),
        ("status.fileTooLarge", #"^Too large: Bridgey sends files up to (\d+) GB$"#, "Too large: Bridgey sends files up to %@ GB"),
    ].map { Pattern(key: $0.0, regex: try! NSRegularExpression(pattern: $0.1), fallback: $0.2) }
}
