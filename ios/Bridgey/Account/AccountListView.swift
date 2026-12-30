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
                ForEach(account.doubles, id: \.entry) { claim in double(claim) }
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
                    if account.signedIn {
                        Button("Start the list again") {
                            account.failure = nil
                            account.step = .enterKey(clean: true)
                        }
                        .accessibilityIdentifier("account.startAgain")
                    }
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
                        Text(title(ask)).foregroundStyle(c.on)
                        Spacer()
                        Text("Answer").foregroundStyle(c.tbi)
                    }
                }
                .accessibilityIdentifier("account.ask")
            }
            .listRowBackground(c.s1)
        }
        if let found = account.deleted {
            Section {
                Text("The copy on your account was deleted on \(found.deletedAt.formatted(date: .long, time: .omitted)).").foregroundStyle(c.on)
                Button("Answer") { account.openDeleted() }.accessibilityIdentifier("account.deletedAnswer")
            }
            .listRowBackground(c.s1)
        }
        if let text = trouble {
            Section { Text(text).foregroundStyle(c.on) }.listRowBackground(c.s1)
        }
        if account.signedIn, account.status.recovery == .none {
            fix(String(localized: "The account needs a recovery key."), "Make one") { account.step = .newList }
        }
        if account.signedIn, account.full || account.status.full {
            fix(String(localized: "Your list is full. Remove the device that is filling it, or start again with your recovery key."), "Start again") { account.step = .enterKey(clean: true) }
        }
        if account.needsSignIn {
            fix(String(localized: "Sign in again to save your devices."), "Sign in") { Task { await account.saveNow() } }
        }
        if account.earlier != nil {
            fix(String(localized: "This account still has your earlier list."), "Replace it") { Task { await account.replaceEarlier() } }
        }
        if account.boxMissing {
            fix(String(localized: "The copy on your account is gone."), "Save it again") { Task { await account.makeNewCopy() } }
        }
    }

    private func title(_ ask: AccountAsk) -> String {
        if ask.kind == .again { return AccountAgain.title(ask) }
        return ask.name.map { String(localized: "\($0) wants to join") } ?? String(localized: "A new device wants to join")
    }

    /// One thing at a time, the most serious first.
    private var trouble: String? {
        if account.conflict { return String(localized: "Two devices started a new list at once. Remove this \(ThisDevice.model) here, then join again.") }
        if account.wentBack { return String(localized: "The copy on your account keeps going back to an older one.") }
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
                } else if device.adderLeft {
                    Text(device.origin).font(.footnote).foregroundStyle(c.on2)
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

    /// A second device under the ID of another one, and whoever added it.
    private func double(_ claim: AccountDevice) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(claim.claim).font(.subheadline.weight(.medium)).foregroundStyle(c.warn).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 20) {
                Button("Remove") { removing = RemoveTarget(id: claim.id, entry: claim.entry, name: claim.name) }
                    .accessibilityLabel("Remove the second \(claim.name)")
                    .accessibilityIdentifier("account.removeDouble")
                if let adder = account.members.first(where: { $0.id == claim.addedBy && !$0.isSelf }) {
                    Button("Remove \(adder.name)") { removing = RemoveTarget(id: adder.id, name: adder.name) }
                        .accessibilityIdentifier("account.removeAdder")
                }
            }
            .buttonStyle(.borderless)
            .foregroundStyle(c.warn)
            .frame(minHeight: 44)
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

/// A device of this list started another one. Who says so is named first, since only the person knows whether it was them.
enum AccountAgain {
    static func title(_ ask: AccountAsk) -> String {
        String(localized: "\(ask.name ?? String(localized: "One of your devices")) started your devices again")
    }
}

/// On the stream, until each is answered or read: a list started again by another device, a deleted box, a new recovery key, and a
/// device that somebody added elsewhere.
struct AccountCards: View {
    @EnvironmentObject private var account: AccountModel
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @State private var removing: RemoveTarget?

    private var again: [AccountAsk] { account.asks.filter { $0.kind == .again } }

    var body: some View {
        Group {
            ForEach(again) { ask in
                card("arrow.triangle.2.circlepath", .purple, AccountAgain.title(ask)) {
                    Button("Answer") { account.open(ask) }.buttonStyle(PillButtonStyle(kind: .tonal))
                }
                .accessibilityIdentifier("card.accountAgain")
            }
            if let found = account.deleted, found.key == nil {
                card("tray", .purple, String(localized: "The copy on your account was deleted on \(found.deletedAt.formatted(date: .long, time: .omitted)).")) {
                    Button("Answer") { account.openDeleted() }.buttonStyle(PillButtonStyle(kind: .tonal))
                }
                .accessibilityIdentifier("card.accountDeleted")
            }
            ForEach(account.openClaims, id: \.entry) { claim in
                card("exclamationmark.triangle", .neutral, claim.claim) {
                    Button("OK") { account.closeClaim(claim) }.buttonStyle(PillButtonStyle(kind: .tonal))
                    Button("Remove") { removing = RemoveTarget(id: claim.id, entry: claim.entry, name: claim.name) }
                        .buttonStyle(PillButtonStyle(kind: .danger))
                        .accessibilityLabel("Remove the second \(claim.name)")
                }
                .accessibilityIdentifier("card.accountDouble")
            }
            ForEach(account.memory.left) { left in
                ForEach(left.brought) { brought in
                    card("laptopcomputer.and.iphone", .blue, String(localized: "\(left.name) left your devices"), String(localized: "It had added \(brought.name).")) {
                        Button("Keep") { account.keepBrought(brought.id) }.buttonStyle(PillButtonStyle(kind: .tonal)).accessibilityLabel("Keep \(brought.name)")
                        Button("Remove \(brought.name)") { removing = RemoveTarget(id: brought.id, name: brought.name) }
                            .buttonStyle(PillButtonStyle(kind: .danger))
                    }
                    .accessibilityIdentifier("card.accountLeft")
                }
            }
            if let by = account.memory.restartedBy {
                card("key", .purple, String(localized: "\(by.isEmpty ? String(localized: "One of your devices") : by) made a new recovery key"), String(localized: "The old one no longer works.")) {
                    Button("OK") { account.closeRestarted() }.buttonStyle(PillButtonStyle(kind: .tonal))
                }
                .accessibilityIdentifier("card.accountRestarted")
            }
            ForEach(account.memory.added) { added in
                card("laptopcomputer.and.iphone", .blue, String(localized: "\(added.name) was added to your devices"), added.by.map { String(localized: "By \($0).") } ?? String(localized: "With your recovery key.")) {
                    Button("OK") { account.closeAdded(added) }.buttonStyle(PillButtonStyle(kind: .tonal))
                    Button("Remove \(added.name)") { removing = RemoveTarget(id: added.deviceID, name: added.name) }
                        .buttonStyle(PillButtonStyle(kind: .danger))
                }
                .accessibilityIdentifier("card.accountAdded")
            }
        }
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: account.memory)
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: account.doubles)
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: again)
        .modifier(RemoveDeviceDialog(device: $removing) { model.notice = $0 })
    }

    private func card(_ symbol: String, _ tint: TileTint, _ title: String, _ detail: String? = nil, @ViewBuilder buttons: () -> some View) -> some View {
        CardShell {
            HStack(alignment: .top, spacing: 12) {
                IconTile(symbol: symbol, tint: tint)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(c.on)
                    if let detail { Text(detail).font(.subheadline).foregroundStyle(c.on2) }
                }
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityElement(children: .combine)
            }
            HStack(spacing: 8) { buttons() }
        }
        .transition(BrandMotion.arrival(reduce: reduce))
    }
}
