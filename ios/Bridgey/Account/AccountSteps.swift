import SwiftUI
import UniformTypeIdentifiers

/// A new recovery key, in the place of the present one.
struct AccountNewKeyView: View {
    @EnvironmentObject private var account: AccountModel
    @State private var old = ""

    var body: some View {
        AccountPage(symbol: "key", tint: .purple, title: String(localized: "Enter your present recovery key"), failure: account.failure) {
            RecoveryKeyField(title: "28 characters", key: $old)
        } actions: {
            Button { Task { await account.newRecoveryKey(oldKey: old) } } label: { AccountBusyLabel("Make a new one", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .disabled(old.isEmpty)
                .accessibilityIdentifier("account.makeKey")
            Button("I don’t have it") {
                account.failure = nil
                account.step = .newList
            }
            .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
            .accessibilityIdentifier("account.noKey")
        }
        .disabled(account.busy)
        .onDisappear { old = "" }
    }
}

/// A recovery key without the present one to vouch for it: a list that Tailscale began, or a key that is lost.
struct AccountNewListView: View {
    @EnvironmentObject private var account: AccountModel

    private var first: Bool { account.status.recovery == .none }

    var body: some View {
        AccountPage(symbol: "key", tint: .purple, title: first ? String(localized: "Make a recovery key") : String(localized: "Start your list again?"),
                    detail: account.members.count > 1 ? String(localized: "Each of your other devices asks before it joins.") : nil, failure: account.failure) {
            Button { Task { await account.newRecoveryKey(oldKey: nil) } } label: { AccountBusyLabel(first ? "Continue" : "Start again", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .accessibilityIdentifier("account.newList")
        }
        .disabled(account.busy)
    }
}

/// A key as people type it: capitals, no corrections, never offered to the keyboard's memory.
struct RecoveryKeyField: View {
    let title: LocalizedStringKey
    @Binding var key: String

    var body: some View {
        TextField(title, text: $key, axis: .vertical)
            .font(.body.monospaced())
            .textInputAutocapitalization(.characters)
            .autocorrectionDisabled()
            .keyboardType(.asciiCapable)
            .lineLimit(1...3)
            .modifier(AccountField())
            .accessibilityIdentifier("account.key")
    }
}

/// The recovery key, until the person has shown that they have it by typing its last four characters. Nothing leads past it.
struct AccountKeyView: View {
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c
    @Environment(\.scenePhase) private var phase
    @State private var last = ""
    @State private var copied = false
    @State private var saving = false
    @State private var file: AccountFile?

    private var groups: [String] { (account.recoveryKey ?? "").split(separator: "-").map(String.init) }

    var body: some View {
        if account.recoveryKey == nil { locked } else { key }
    }

    private var why: String { String(localized: "If a device is stolen, this key is how you take your devices back. We do not have it.") }

    /// Bridgey was closed on it: the lock first.
    private var locked: some View {
        AccountPage(symbol: "key", tint: .purple, title: String(localized: "Save your recovery key"), detail: why, failure: account.failure) {
            Button { Task { await account.showKey() } } label: { AccountBusyLabel("Show the key", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .accessibilityIdentifier("account.showKey")
        }
        .disabled(account.busy)
    }

    private var key: some View {
        AccountPage(symbol: "key", tint: .purple, title: String(localized: "Save your recovery key"), detail: why, failure: account.failure) {
            VStack(spacing: 16) {
                VStack(spacing: 10) {
                    ForEach(Array(stride(from: 0, to: groups.count, by: 2)), id: \.self) { i in
                        HStack(spacing: 0) {
                            ForEach(groups[i..<min(i + 2, groups.count)], id: \.self) { Text($0).frame(maxWidth: .infinity) }
                        }
                    }
                }
                .font(BrandFont.heading(28, relativeTo: .title))
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.6)
                .foregroundStyle(c.on)
                // The app switcher keeps a picture of the last screen: not of this.
                .opacity(phase == .active ? 1 : 0)
                .privacySensitive()
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Recovery key")
                .accessibilityValue(groups.map { $0.map(String.init).joined(separator: " ") }.joined(separator: ", "))
                .accessibilityIdentifier("account.recoveryKey")
                HStack(spacing: 10) {
                    Button(copied ? "Copied" : "Copy", action: copy)
                        .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                        .accessibilityIdentifier("account.copyKey")
                    Button("Save as PDF") {
                        guard let key = account.recoveryKey else { return }
                        file = AccountFile(data: RecoveryKeyPage.pdf(key))
                        saving = true
                    }
                    .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                    .accessibilityIdentifier("account.savePDF")
                }
            }
            .padding(20)
            .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(c.s1))
            TextField("Last four characters", text: $last)
                .textInputAutocapitalization(.characters)
                .autocorrectionDisabled()
                .keyboardType(.asciiCapable)
                .submitLabel(.done)
                .onSubmit(done)
                .modifier(AccountField())
                .accessibilityIdentifier("account.lastFour")
        } actions: {
            Button(action: done) { AccountBusyLabel("Done", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .disabled(last.trimmingCharacters(in: .whitespaces).count < 4 || account.busy)
                .accessibilityIdentifier("account.keyDone")
        }
        .fileExporter(isPresented: $saving, document: file, contentType: .pdf, defaultFilename: String(localized: "Bridgey recovery key")) { _ in file = nil }
        .onDisappear { file = nil }
    }

    private func done() {
        guard last.trimmingCharacters(in: .whitespaces).count >= 4 else { return }
        Task { await account.saved(lastFour: last) }
    }

    /// On this device's clipboard only, never the one shared with other Apple devices, and gone after two minutes.
    private func copy() {
        guard let key = account.recoveryKey else { return }
        UIPasteboard.general.setItems([[UTType.plainText.identifier: key]], options: [.localOnly: true, .expirationDate: Date().addingTimeInterval(120)])
        copied = true
        UIAccessibility.post(notification: .announcement, argument: String(localized: "Copied"))
    }
}

/// Joining the list from a new device: it is seen by the person's other devices while this is open, shows the code, and waits
/// for the yes on the other one.
struct AccountJoinView: View {
    @EnvironmentObject private var account: AccountModel
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.openURL) private var openURL

    var body: some View {
        ZStack {
            page.id(stage).transition(BrandMotion.forward(reduce: reduce))
        }
        .animation(BrandMotion.animation(BrandMotion.page, reduce: reduce), value: stage)
        .onAppear { model.pairingScreen(open: true) }
        .onDisappear { model.pairingScreen(open: false) }
    }

    private var stage: String {
        if account.status.state == .waiting { return "check" }
        switch model.pairing {
        case .idle: return "look"
        case .dialling: return "dial"
        case .waiting: return "allow"
        case .code: return "code"
        case .confirming, .paired: return "wait"
        case .failed: return "failed"
        }
    }

    @ViewBuilder private var page: some View {
        if account.status.state == .waiting {
            AccountPage(symbol: "desktopcomputer", tint: .green, title: String(localized: "Open Bridgey on a computer with Tailscale"), failure: account.failure, content: { ProgressView() }) { cancel }
        } else {
            switch model.pairing {
            case .idle: look
            case let .dialling(_, name): wait(String(localized: "Connecting to \(name)…"))
            case let .waiting(_, name): wait(String(localized: "Choose Allow pairing on \(name)"))
            case let .code(_, name, code):
                AccountPage(tint: .green, title: String(localized: "Does \(name) show this code?")) {
                    AccountCode(code: code)
                } actions: {
                    HStack(spacing: 10) {
                        Button("Cancel") { model.confirmCode(false) }
                            .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                            .accessibilityIdentifier("account.codeCancel")
                        Button("Codes match") { model.confirmCode(true, holdScreens: true) }
                            .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                            .accessibilityIdentifier("account.codesMatch")
                    }
                    useKey
                }
            case let .confirming(_, name, _), let .paired(name): wait(String(localized: "Answer on \(name)"))
            case let .failed(name, reason):
                AccountPage(symbol: "exclamationmark.triangle", tint: .neutral, title: PairingState.failureText(reason, name: name)) {
                    Button("Try again") { model.clearPairingResult() }.buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                    useKey
                }
            }
        }
    }

    private var look: some View {
        AccountPage(tint: .green, title: String(localized: "Open Bridgey on one of your devices"), detail: String(localized: "On the same Wi-Fi or over Tailscale."), failure: account.failure) {
            if model.localNetwork == .denied {
                VStack(spacing: 12) {
                    Text("Local Network is off for Bridgey.").font(.subheadline).foregroundStyle(c.warn)
                    Button("Open Settings") { if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) } }
                        .buttonStyle(PillButtonStyle(kind: .tonal))
                }
            } else if model.nearby.isEmpty {
                ProgressView()
            }
            VStack(spacing: 10) {
                ForEach(model.nearby) { device in
                    Button { model.pair(device) } label: {
                        HStack(spacing: 12) {
                            DeviceRingView(state: .nearby, platform: device.platform, size: 40)
                            Text(device.name).font(.body.weight(.semibold)).foregroundStyle(c.on).lineLimit(1)
                            Spacer(minLength: 8)
                            Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(c.on2)
                        }
                        .padding(12)
                        .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(c.s1))
                        .contentShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
                    }
                    .buttonStyle(PressScaleStyle())
                    .accessibilityLabel(device.name)
                    .accessibilityIdentifier("account.nearby")
                }
            }
            .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.nearby)
        } actions: { useKey }
    }

    private func wait(_ title: String) -> some View {
        AccountPage(tint: .green, title: title, failure: account.failure, content: { ProgressView() }) { cancel }
    }

    private var cancel: some View {
        Button("Cancel") { account.stopJoining() }.buttonStyle(PillButtonStyle(kind: .outline, fill: true))
    }

    /// Only an account has a copy to open.
    @ViewBuilder private var useKey: some View {
        if account.signedIn {
            Button("Use my recovery key") {
                model.cancelPairing()
                account.failure = nil
                account.step = .enterKey(clean: false)
            }
            .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
            .accessibilityIdentifier("account.useKey")
        }
    }
}

struct AccountEnterKeyView: View {
    let clean: Bool
    @EnvironmentObject private var account: AccountModel
    @State private var key = ""

    var body: some View {
        AccountPage(symbol: "key", tint: .purple, title: String(localized: "Enter your recovery key"), failure: account.failure) {
            RecoveryKeyField(title: "28 characters", key: $key)
        } actions: {
            Button { Task { await account.openWithKey(key, clean: clean) } } label: { AccountBusyLabel("Continue", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .disabled(key.isEmpty)
                .accessibilityIdentifier("account.openWithKey")
            if account.canTryOlder {
                Button("Try an older copy") { Task { await account.openOlder(key) } }
                    .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
            }
        }
        .disabled(account.busy)
        .onDisappear { key = "" }
    }
}

/// What the key opened, before anything is taken from it.
struct AccountRestoreView: View {
    let found: AccountRestore
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c

    var body: some View {
        AccountPage(tint: .green, title: found.clean ? String(localized: "Which devices come along?") : String(localized: "Restore these devices?"), detail: detail, failure: account.failure) {
            if found.clean {
                if !rows.isEmpty {
                    AccountDeviceBox {
                        ForEach(rows, id: \.first?.entry) { group in
                            if group.contains(where: \.same) {
                                Text("Two devices claim to be this one. Tick only the one you know.")
                                    .font(.footnote.weight(.medium)).foregroundStyle(c.warn).fixedSize(horizontal: false, vertical: true).padding(.top, 10)
                            }
                            ForEach(group, id: \.entry) { tick($0) }
                        }
                    }
                }
            } else {
                AccountDeviceBox {
                    ForEach(found.devices, id: \.entry) { device in
                        HStack(spacing: 12) {
                            DeviceRingView(state: .offline, platform: device.platform, size: 36)
                            Text(device.name).font(.body).foregroundStyle(c.on).lineLimit(1)
                            Spacer(minLength: 0)
                        }
                        .padding(.vertical, 10)
                        .accessibilityElement(children: .combine)
                    }
                }
            }
            ForEach(found.doubles, id: \.entry) { Text($0.claim).font(.footnote).foregroundStyle(c.warn).multilineTextAlignment(.center) }
        } actions: {
            Button { Task { await account.restore() } } label: { AccountBusyLabel(found.clean ? "Start again" : "Restore", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .accessibilityIdentifier("account.restore")
            if !found.clean {
                Button("Start the list again") { account.startCleanInstead() }
                    .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                    .accessibilityIdentifier("account.startClean")
            }
        }
        .disabled(account.busy)
    }

    /// One row for each membership. Those that claim the same ID stand together, whether listed or removed.
    private var rows: [[AccountDevice]] {
        var groups: [[AccountDevice]] = []
        for device in found.devices + found.removed {
            if let i = groups.firstIndex(where: { $0[0].id == device.id }) { groups[i].append(device) } else { groups.append([device]) }
        }
        return groups
    }

    private func tick(_ device: AccountDevice) -> some View {
        let off = found.removed.contains { $0.entry == device.entry }
        return AccountTick(device: device, detail: off ? String(localized: "Removed") + " · " + device.origin : device.origin, on: found.keep.contains(device.entry)) { account.keep(device, $0) }
    }

    private var detail: String? {
        if found.clean {
            // Nobody else is asked about these, so which ones is worth a thought.
            return String(localized: "Those you choose are trusted at once. The others have to join again.")
        }
        return found.lastChange.map { String(localized: "Last changed \($0.formatted(date: .long, time: .shortened))") }
    }
}
