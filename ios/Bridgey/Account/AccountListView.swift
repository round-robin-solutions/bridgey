import SwiftUI

/// The list of devices, and what can be done with it and with the account.
struct AccountListView: View {
    @Binding var signingIn: Bool
    @EnvironmentObject private var account: AccountModel
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c
    @Environment(\.openURL) private var openURL
    @State private var removing: RemoveTarget?
    @State private var leaving = false
    @State private var deleting = false
    @State private var password = ""
    @State private var saving = false
    @State private var file: AccountFile?

    var body: some View {
        List {
            if let failure = account.failure { Section { AccountFailure(text: failure).frame(maxWidth: .infinity) }.listRowBackground(c.s1) }
            if let note = account.note { Section { Text(note).foregroundStyle(c.on) }.listRowBackground(c.s1) }
            attention
            Section {
                ForEach(account.members) { device in row(device) }
            } header: { Text("Your devices") }
                .listRowBackground(c.s1)
            if !account.others.isEmpty {
                Section {
                    ForEach(account.others) { device in other(device) }
                } header: { Text("Paired, not on your list") }
                    .listRowBackground(c.s1)
            }
            Section {
                if account.status.account {
                    Button("New recovery key") {
                        account.failure = nil
                        account.step = .newKey
                    }
                    .accessibilityIdentifier("account.newKey")
                }
                Button("Save a copy") {
                    Task {
                        guard let data = await account.copy() else { return }
                        file = AccountFile(data: data)
                        saving = true
                    }
                }
                .accessibilityIdentifier("account.saveCopy")
                NavigationLink("What we store") { AccountStoreView() }
            }
            .listRowBackground(c.s1)
            accountSection
            Section {
                Button("Remove this \(ThisDevice.model)", role: .destructive) { leaving = true }
                    .accessibilityIdentifier("account.leave")
            }
            .listRowBackground(c.s1)
        }
        .disabled(account.busy)
        .scrollContentBackground(.hidden)
        .background(c.bg.ignoresSafeArea())
        .modifier(RemoveDeviceDialog(device: $removing))
        .confirmationDialog("Remove this \(ThisDevice.model)?", isPresented: $leaving, titleVisibility: .visible) {
            Button("Remove", role: .destructive) { Task { await account.leave() } }
        } message: {
            if account.members.count > 1 {
                Text("Devices it knows only from the list are forgotten here.")
            } else if account.status.account {
                Text("It is the last one. Only your recovery key brings the list back.")
            } else {
                Text("It is the last one, so the list is deleted.")
            }
        }
        .alert("Delete your account?", isPresented: $deleting) {
            SecureField("Password", text: $password)
            Button("Delete", role: .destructive) {
                let given = password
                password = ""
                Task { await account.deleteAccount(password: given) }
            }
            Button("Cancel", role: .cancel) { password = "" }
        } message: {
            Text("This can’t be undone.")
        }
        .fileExporter(isPresented: $saving, document: file, contentType: .json, defaultFilename: "Bridgey") { _ in file = nil }
    }

    // MARK: What needs the person

    @ViewBuilder private var attention: some View {
        ForEach(account.asks) { ask in
            Section {
                Button { account.open(ask) } label: {
                    HStack {
                        Text(ask.name.map { String(localized: "\($0) wants to join") } ?? String(localized: "A new device wants to join")).foregroundStyle(c.on)
                        Spacer()
                        Text("Answer").foregroundStyle(c.tbi)
                    }
                }
                .accessibilityIdentifier("account.ask")
            }
            .listRowBackground(c.s1)
        }
        if let notice = account.status.notice {
            Section { RecoveryNoticeText(notice: notice) }.listRowBackground(c.s1)
        }
        if let text = trouble {
            Section { Text(text).foregroundStyle(c.on) }.listRowBackground(c.s1)
        }
        if account.status.recovery == .unsaved {
            fix(String(localized: "Your recovery key isn’t saved."), "Make a new one") { account.step = .newKey }
        } else if account.signedIn, account.status.recovery == .none {
            fix(String(localized: "The account needs a recovery key."), "Make one") { Task { await account.newRecoveryKey(oldKey: nil) } }
        }
        if account.full, account.signedIn {
            fix(AccountOpFault(code: "full").text, "Start a clean list") { account.step = .enterKey(clean: true) }
        }
        if account.boxMissing {
            fix(String(localized: "The saved copy in your account is gone."), "Save it again") { Task { await account.makeNewCopy() } }
        } else if account.refused {
            fix(String(localized: "Another recovery key replaced yours in the account."), "Replace the saved copy") { Task { await account.makeNewCopy() } }
        }
    }

    /// One thing at a time, the most serious first.
    private var trouble: String? {
        if account.otherList { return AccountOpFault(code: "other_list").text }
        if account.conflict { return String(localized: "Two devices started a new list at once. Remove this \(ThisDevice.model) here, then join again.") }
        if account.wentBack { return String(localized: "The saved copy in your account keeps going back to an older one.") }
        if account.status.keyMissing { return AccountOpFault(code: "no_key").text }
        if account.status.unconfirmed { return String(localized: "Not compared with another of your devices yet.") }
        return nil
    }

    private func fix(_ text: String, _ button: LocalizedStringKey, action: @escaping () -> Void) -> some View {
        Section {
            Text(text).foregroundStyle(c.on)
            Button(button, action: action)
        }
        .listRowBackground(c.s1)
    }

    // MARK: Rows

    private func row(_ device: AccountDevice) -> some View {
        HStack(spacing: 12) {
            DeviceRingView(state: device.isSelf || model.device(device.id)?.connected == true ? .connected : .offline, platform: device.platform, size: 32)
            VStack(alignment: .leading, spacing: 2) {
                Text(device.name).foregroundStyle(c.on)
                if device.isSelf {
                    Text("This \(ThisDevice.model)").font(.footnote).foregroundStyle(c.on2)
                } else if account.needsPairing.contains(device.id) {
                    Text("Forget it, then pair it again").font(.footnote).foregroundStyle(c.warn)
                }
            }
            Spacer(minLength: 8)
            if !device.isSelf {
                Button("Remove") { removing = RemoveTarget(id: device.id, name: device.name) }
                    .buttonStyle(.borderless)
                    .foregroundStyle(c.warn)
                    .frame(minHeight: 44)
                    .accessibilityLabel("Remove \(device.name)")
                    .accessibilityIdentifier("account.remove")
            }
        }
    }

    private func other(_ device: DeviceItem) -> some View {
        HStack(spacing: 12) {
            DeviceRingView(state: device.ring, platform: device.platform, size: 32)
            Text(device.name).foregroundStyle(c.on)
            Spacer(minLength: 8)
            if account.asked.contains(device.id) {
                Text("Answer there").font(.footnote).foregroundStyle(c.on2)
            } else if device.connected {
                Button(account.memory.onlyHere.contains(device.id) ? "Trust on all my devices" : "Add") { Task { await account.add(device) } }
                    .buttonStyle(.borderless)
                    .foregroundStyle(c.tbi)
                    .frame(minHeight: 44)
                    .accessibilityHint(device.name)
                    .accessibilityIdentifier("account.add")
            } else {
                Text("Not connected").font(.footnote).foregroundStyle(c.on2)
            }
        }
    }

    // MARK: The account

    @ViewBuilder private var accountSection: some View {
        if let session = account.session {
            Section {
                Text(session.email).foregroundStyle(c.on).textSelection(.enabled)
                Button("Sign out") { Task { await account.signOut() } }
                    .accessibilityIdentifier("account.signOut")
                Button("Delete account", role: .destructive) {
                    // The service checks who is asking: a password here, or Google on its own page.
                    if session.method == .password { deleting = true } else if let page = account.service?.deletePage { openURL(page) }
                }
                .accessibilityIdentifier("account.delete")
            }
            .listRowBackground(c.s1)
        } else if account.service != nil {
            Section {
                Button(account.status.account ? "Sign in" : "Add an account") {
                    account.failure = nil
                    signingIn = true
                }
                .accessibilityIdentifier("account.signIn")
            }
            .listRowBackground(c.s1)
        }
    }
}

struct RecoveryNoticeText: View {
    let notice: AccountStatus.Notice
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("\(notice.name ?? String(localized: "One of your devices")) made a new recovery key").font(.subheadline.weight(.semibold)).foregroundStyle(c.on)
            Text("The old one stops on \(notice.endsAt.formatted(date: .long, time: .omitted)).").font(.subheadline).foregroundStyle(c.on2)
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("account.recoveryNotice")
    }
}

/// On the stream: a device somebody added elsewhere, and a new recovery key somebody made elsewhere.
struct AccountCards: View {
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @State private var removing: RemoveTarget?

    var body: some View {
        Group {
            if let notice = account.openNotice {
                CardShell {
                    HStack(alignment: .top, spacing: 12) {
                        IconTile(symbol: "key", tint: .purple)
                        RecoveryNoticeText(notice: notice)
                    }
                    HStack(spacing: 8) {
                        Button("OK") { account.closeNotice() }.buttonStyle(PillButtonStyle(kind: .tonal))
                        if let id = notice.deviceID, let name = notice.name, !account.isSelf(id) { remove(id, name) }
                    }
                }
                .transition(BrandMotion.arrival(reduce: reduce))
            }
            ForEach(account.memory.added) { added in
                CardShell {
                    HStack(alignment: .top, spacing: 12) {
                        IconTile(symbol: "laptopcomputer.and.iphone", tint: .blue)
                        VStack(alignment: .leading, spacing: 3) {
                            Text("\(added.name) was added to your devices").font(.subheadline.weight(.semibold)).foregroundStyle(c.on)
                            Text(added.by.map { String(localized: "By \($0).") } ?? String(localized: "With your recovery key.")).font(.subheadline).foregroundStyle(c.on2)
                        }
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityElement(children: .combine)
                    }
                    HStack(spacing: 8) {
                        Button("OK") { account.closeAdded(added) }.buttonStyle(PillButtonStyle(kind: .tonal))
                        remove(added.deviceID, added.name)
                    }
                }
                .accessibilityIdentifier("card.accountAdded")
                .transition(BrandMotion.arrival(reduce: reduce))
            }
        }
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: account.memory)
        .modifier(RemoveDeviceDialog(device: $removing))
    }

    private func remove(_ id: String, _ name: String) -> some View {
        Button("Remove \(name)") { removing = RemoveTarget(id: id, name: name) }
            .buttonStyle(PillButtonStyle(kind: .danger))
    }
}
