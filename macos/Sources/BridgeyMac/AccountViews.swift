import AppKit
import SwiftUI

/*
 * Settings > Devices > Account, and the windows for joining, approving and the recovery key. They draw from plain values and
 * closures, so screenshots render every state. The same screens are on phones and the other computers.
 */

enum AccountText {
    static var title: String { L10n.text("account.title", fallback: "Account") }
    static var newKey: String { L10n.text("account.key.new", fallback: "New Recovery Key") }
    static var saveCopy: String { L10n.text("account.copy", fallback: "Save a Copy") }
    static var stored: String { L10n.text("account.stored", fallback: "What We Store") }
    static var delete: String { L10n.text("account.delete", fallback: "Delete Account") }
    static var signOut: String { L10n.text("account.signOut", fallback: "Sign Out") }
    static var signIn: String { L10n.text("account.signIn", fallback: "Sign In") }
    static var leave: String { L10n.text("account.leave", fallback: "Leave") }
    static var add: String { L10n.text("account.add", fallback: "Add") }
    static var notMe: String { L10n.text("account.notMe", fallback: "Not Me") }
    static var codesMatch: String { L10n.text("account.codesMatch", fallback: "Codes Match") }
    static var continueTitle: String { L10n.text("account.continue", fallback: "Continue") }
    static var tryAgain: String { L10n.text("account.tryAgain", fallback: "Try Again") }
    static var useKey: String { L10n.text("account.useKey", fallback: "Use My Recovery Key") }
    static var remove: String { L10n.text("action.remove", fallback: "Remove") }
    static var saveKey: String { L10n.text("account.key.title", fallback: "Save your recovery key") }
    static var join: String { L10n.text("account.restore.action", fallback: "Join") }
    static var onlyYou: String { L10n.text("account.again.detail", fallback: "Only say yes if you did this yourself.") }
    static var startAgain: String { L10n.text("account.clean.action", fallback: "Start Again") }
    static var notNow: String { L10n.text("account.notNow", fallback: "Not Now") }
    static var signOutOthers: String { L10n.text("account.signOutOthers", fallback: "Sign Out Other Devices") }
    static var google: String { L10n.text("account.google", fallback: "Continue with Google") }

    static func again(_ name: String) -> String {
        String(format: L10n.text("account.again.title", fallback: "%@ started your devices again. Join?"), name)
    }

    static func deleted(_ box: AccountDeletedBox) -> String {
        String(format: L10n.text("account.deleted.title", fallback: "The copy on your account was deleted on %@. Put it back?"), day(box.deletedAt))
    }
    static var cancel: String { PairingCopy.cancel }

    // What Touch ID and the password prompt say after "Bridgey is trying to".
    static var reasonAdd: String { L10n.text("account.reason.add", fallback: "add a device to your list") }
    static var reasonRemove: String { L10n.text("account.reason.remove", fallback: "remove a device from your list") }
    static var reasonKey: String { L10n.text("account.reason.key", fallback: "make a recovery key") }
    static var reasonShowKey: String { L10n.text("account.reason.showKey", fallback: "show your recovery key") }
    static var reasonRestore: String { L10n.text("account.reason.restore", fallback: "restore this Mac") }

    static func kind(_ platform: String) -> String {
        platform == "ios" ? L10n.text("account.kind.ios", fallback: "an iPhone or iPad") : MeshInvites.kindName(platform)
    }

    static func notice(_ notice: AccountNotice) -> String {
        switch notice.kind {
        case .added:
            guard let by = notice.by, !by.isEmpty else { return String(format: L10n.text("account.notice.added", fallback: "%@ was added to your devices"), notice.name) }
            return String(format: L10n.text("account.notice.addedBy", fallback: "%1$@ was added by %2$@"), notice.name, by)
        case .conflict: return L10n.text("account.notice.conflict", fallback: "Another list was started with your recovery key")
        case .newer: return AccountProblem.newer.text
        case .left: return String(format: L10n.text("account.notice.left", fallback: "%1$@ left your devices. It had added %2$@."), notice.by ?? "", notice.name)
        case .restarted:
            guard let by = notice.by, !by.isEmpty else { return L10n.text("account.notice.newKey", fallback: "A new recovery key was made. The old one no longer works.") }
            return String(format: L10n.text("account.notice.newKeyBy", fallback: "%@ made a new recovery key. The old one no longer works."), by)
        case .wentBack: return L10n.text("account.notice.wentBack", fallback: "The account on our server went back to an older copy")
        }
    }

    static func double(_ name: String, by: String?) -> String {
        guard let by, !by.isEmpty else { return String(format: L10n.text("account.double", fallback: "A second %@. Not trusted."), name) }
        return String(format: L10n.text("account.doubleBy", fallback: "A second %1$@, added by %2$@. Not trusted."), name, by)
    }

    /// Who added a device, and when, so that one nobody here added is noticed.
    static func added(_ date: Date?, by: String?, left: Bool = false) -> String? {
        guard let date else { return nil }
        if left {
            guard let by, !by.isEmpty else { return String(format: L10n.text("account.added.left", fallback: "Added %@ by a device that left by itself"), day(date)) }
            return String(format: L10n.text("account.addedBy.left", fallback: "Added by %1$@, which left by itself, %2$@"), by, day(date))
        }
        guard let by, !by.isEmpty else { return String(format: L10n.text("account.added", fallback: "Added %@"), day(date)) }
        return String(format: L10n.text("account.addedBy", fallback: "Added by %1$@, %2$@"), by, day(date))
    }

    static func day(_ date: Date) -> String {
        let format = DateFormatter()
        format.dateStyle = .medium
        format.timeStyle = .none
        if let language = L10n.language { format.locale = Locale(identifier: language) }
        return format.string(from: date)
    }

    static func symbol(_ platform: String) -> String {
        switch platform {
        case "macos": "laptopcomputer"
        case "windows", "linux": "desktopcomputer"
        default: BrandSymbol.phone
        }
    }
}

struct AccountDisplay: Equatable {
    var available = false
    var hasServices = false
    var signedIn = false
    var google = false
    var email: String?
    var status = AccountStatus()
    var members: [AccountMember] = []
    /// How many devices wait for a computer to check them on Tailscale.
    var unchecked = 0
    var unlisted: [AccountPaired] = []
    var differs: [AccountMember] = []
    /// What the devices that added these are called, by their ID.
    var doubles: [AccountNamed] = []
    var near: [AccountNear] = []
    var notices: [AccountNotice] = []
    /// The device that started again and asks this Mac along.
    var invitedBy: String?
    var earlier = false
    var deleted: AccountDeletedBox?
    var boxGone = false
    var boxRefused = false
    var boxWaits = false
    var busy = false
    var problem: AccountProblem?
    var config = AccountSignInConfig()
    /// Opened from setup, which only restores.
    var restoring = false

    var listed: Bool { status.state == .on }
    /// It has an account, whether or not this Mac is signed in to it now.
    var hasAccount: Bool { status.via.contains("account") }

    init() {}

    @MainActor init(_ account: AccountController) {
        available = account.available
        hasServices = account.hasServices
        signedIn = account.signedIn
        google = account.record.google
        email = account.record.email
        status = account.status
        members = account.trust.members
        unchecked = account.status.state == .on ? account.trust.waiting.filter { $0.why == .check }.count : 0
        unlisted = account.unlisted
        differs = account.differs
        notices = account.record.notices
        doubles = account.trust.doubles
        near = account.near
        if case let .again(_, name, _) = account.invitation { invitedBy = name }
        earlier = account.earlier != nil
        deleted = account.deleted
        boxGone = account.boxGone
        boxRefused = account.boxRefused
        boxWaits = account.boxWaits
        busy = account.busy
        // A window that is open shows it itself.
        problem = account.step == nil ? account.problem : nil
        config = account.signInConfig
        restoring = account.onRestored != nil
    }
}

struct AccountActions {
    var submit: (_ email: String, _ password: String, AccountMode) -> Void = { _, _, _ in }
    var google: (AccountMode) -> Void = { _ in }
    var tailscale: (AccountMode) -> Void = { _ in }
    var resetPassword: (String) -> Void = { _ in }
    var stopWaiting: () -> Void = {}
    var open: (AccountMode) -> Void = { _ in }
    /// The person began to type an address: ask what the service offers. Looking at Settings contacts nobody.
    var prepare: () -> Void = {}
    var resume: () -> Void = {}
    var clearProblem: () -> Void = {}
    var add: (AccountPaired) -> Void = { _ in }
    var remove: (String) -> Void = { _ in }
    var removeDouble: (AccountNamed) -> Void = { _ in }
    var leave: () -> Void = {}
    var signOut: () -> Void = {}
    var newKey: () -> Void = {}
    var showKey: () -> Void = {}
    var meet: (AccountNear) -> Void = { _ in }
    var openInvitation: () -> Void = {}
    var openDeleted: () -> Void = {}
    var replaceEarlier: () -> Void = {}
    var finishBox: () -> Void = {}
    var useKey: () -> Void = {}
    var makeNewBox: () -> Void = {}
    var saveCopy: () -> Void = {}
    var delete: () -> Void = {}
    var closeNotice: (String) -> Void = { _ in }
}

extension AccountController {
    var actions: AccountActions {
        AccountActions(submit: { [weak self] in self?.submit(email: $0, password: $1, mode: $2) }, google: { [weak self] in self?.google(mode: $0) },
                       tailscale: { [weak self] in self?.tailscale(mode: $0) }, resetPassword: { [weak self] in self?.resetPassword($0) },
                       stopWaiting: { [weak self] in self?.stopWaitingForBrowser() }, open: { [weak self] in self?.open($0) },
                       prepare: { [weak self] in self?.loadConfig() }, resume: { [weak self] in self?.resume() },
                       clearProblem: { [weak self] in self?.problem = nil }, add: { [weak self] in self?.add($0) },
                       remove: { [weak self] in self?.remove($0) }, removeDouble: { [weak self] in self?.removeDouble($0) }, leave: { [weak self] in self?.leave() },
                       signOut: { [weak self] in self?.signOut() }, newKey: { [weak self] in self?.askNewKey() },
                       showKey: { [weak self] in self?.showKey() }, meet: { [weak self] in self?.meet($0) },
                       openInvitation: { [weak self] in self?.openInvitation() }, openDeleted: { [weak self] in self?.openDeleted() },
                       replaceEarlier: { [weak self] in self?.replaceEarlier() }, finishBox: { [weak self] in self?.finishBox() },
                       useKey: { [weak self] in self?.useRecoveryKey() }, makeNewBox: { [weak self] in self?.makeNewBox() },
                       saveCopy: { [weak self] in self?.saveCopy() }, delete: { [weak self] in self?.askDeleteAccount() },
                       closeNotice: { [weak self] in self?.dismissNotice($0) })
    }
}

// MARK: - The card in Settings

struct AccountCard: View {
    let display: AccountDisplay
    let actions: AccountActions
    @State private var mode = AccountMode.create
    @State private var removing: AccountMember?
    @State private var leaving = false
    @State private var showsStored = false

    var body: some View {
        if display.available {
            Group {
                if display.listed { manage } else { off }
            }
            .sheet(isPresented: $showsStored) { AccountStoredSheet(hasServices: display.hasServices) { showsStored = false } }
        }
    }

    // MARK: No list

    private var off: some View {
        FeatureCard(card: .account, headerAnchor: AccountText.title) {
            VStack(spacing: 0) {
                switch display.status.state {
                case .waiting:
                    alert(L10n.text("account.state.waiting", fallback: "Open Bridgey on one of your computers")) {
                        Button(AccountText.cancel, action: actions.leave).buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                    }
                case .device:
                    alert(L10n.text("account.state.device", fallback: "Only one device trusts this Mac")) {
                        Button(AccountText.leave, action: actions.leave).buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                    }
                case .removed: alert(L10n.text("account.state.removed", fallback: "This Mac was removed from your devices")) { EmptyView() }
                case .reset: alert(L10n.text("account.state.reset", fallback: "Your list was started again without this Mac")) { EmptyView() }
                default: EmptyView()
                }
                if display.signedIn {
                    SettingsRow(title: display.email ?? AccountText.title) {
                        Button(AccountText.signOut, action: actions.signOut).buttonStyle(PillButtonStyle(kind: .outline, height: 28)).disabled(display.busy)
                        button(AccountText.continueTitle, actions.resume)
                    }
                } else if display.status.state != .waiting {
                    AccountSignInForm(display: display, actions: actions, mode: $mode, showStored: { showsStored = true })
                        .frame(width: 330)
                        .padding(.vertical, 22)
                        .frame(maxWidth: .infinity)
                        .overlay(alignment: .top) { AccountHairline() }
                }
            }
            .settingsSearchSkip()
        }
    }

    // MARK: On a list

    private var manage: some View {
        FeatureCard(card: .account, headerAnchor: AccountText.title) {
            VStack(alignment: .leading, spacing: 0) {
                alerts
                who
                ForEach(display.members) { member in row(member) }
                ForEach(display.doubles) { device in double(device) }
                if display.unchecked > 0 {
                    SettingsRow(title: L10n.text("account.unchecked", fallback: "A new device waits for Tailscale")) { EmptyView() }
                }
                ForEach(display.differs) { member in
                    SettingsRow(title: member.name, subtitle: L10n.text("account.differs", fallback: "Its identity changed. Forget it, then pair it again."),
                                subtitleIsWarning: true) { EmptyView() }
                }
                ForEach(display.unlisted) { device in row(device) }
                ForEach(display.near) { device in
                    SettingsRow(title: device.name, subtitle: "Tailscale") {
                        Button(AccountText.add) { actions.meet(device) }
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                            .disabled(display.busy)
                            .accessibilityLabel(String(format: L10n.text("account.add.label", fallback: "Add %@ to your list"), device.name))
                    }
                }
            }
            .settingsSearchSkip()
        } more: {
            if display.status.recovery == "set" {
                SettingsRow(title: AccountText.newKey) { button(L10n.text("account.key.make", fallback: "Make a New Key"), actions.newKey) }
            }
            SettingsRow(title: AccountText.saveCopy) { button(L10n.text("account.copy.save", fallback: "Save\u{2026}"), actions.saveCopy) }
            SettingsRow(title: AccountText.stored) { button(L10n.text("account.show", fallback: "Show")) { showsStored = true } }
            if display.signedIn {
                SettingsRow(title: AccountText.delete) {
                    Button(L10n.text("account.delete.open", fallback: "Delete\u{2026}"), action: actions.delete)
                        .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
                        .disabled(display.busy)
                }
            }
        }
        .confirmationDialog(String(format: L10n.text("account.remove.title", fallback: "Remove %@?"), removing?.name ?? ""),
                            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing) { member in
            Button(AccountText.remove, role: .destructive) { actions.remove(member.id) }
        } message: { _ in
            Text(L10n.text("account.remove.body", fallback: "Your other devices trust it until they are next online."))
        }
        .confirmationDialog(L10n.text("account.leave.title", fallback: "Take this Mac off your list?"), isPresented: $leaving) {
            Button(AccountText.remove, role: .destructive, action: actions.leave)
        } message: {
            Text(leaveText)
        }
    }

    private var leaveText: String {
        guard display.members.count < 2 else {
            return L10n.text("account.leave.body", fallback: "To add it again you need a yes on another device.")
        }
        return display.hasAccount
            ? L10n.text("account.leave.last", fallback: "This is your last device. After this only your recovery key opens the account.")
            : L10n.text("account.leave.gone", fallback: "This is your last device, so the list is deleted.")
    }

    /// The sign-in, which is apart from the list: without one this Mac stays on it, and hears of changes from the others.
    @ViewBuilder private var who: some View {
        if display.signedIn {
            SettingsRow(title: display.email ?? AccountText.title) {
                Button(AccountText.signOut, action: actions.signOut).buttonStyle(PillButtonStyle(kind: .outline, height: 28)).disabled(display.busy)
            }
        } else if display.hasServices {
            SettingsRow(title: AccountText.title) { button(AccountText.signIn) { actions.open(display.hasAccount ? .join : .create) } }
        }
    }

    private func row(_ member: AccountMember) -> some View {
        SettingsRow(title: member.name, subtitle: member.isSelf ? L10n.text("settings.thisMac", fallback: "This Mac") : added(member)) {
            Button(AccountText.remove) { if member.isSelf { leaving = true } else { removing = member } }
                .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
                .disabled(display.busy)
                .accessibilityLabel(String(format: L10n.text("account.remove.label", fallback: "Remove %@"), member.name))
        }
    }

    private func added(_ member: AccountMember) -> String? {
        AccountText.added(member.addedAt, by: member.addedByName, left: member.adderLeft)
    }

    /// It claims another device's ID. Off with it, and with the one that added it.
    private func double(_ device: AccountNamed) -> some View {
        let adder = display.members.first { $0.id == device.addedBy }
        return SettingsRow(title: AccountText.double(device.name, by: device.addedByName)) {
            if let adder, !adder.isSelf {
                Button(String(format: L10n.text("account.remove.label", fallback: "Remove %@"), adder.name)) { removing = adder }
                    .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
            }
            Button(AccountText.remove) { actions.removeDouble(device) }.buttonStyle(PillButtonStyle(kind: .danger, height: 28))
        }
        .disabled(display.busy)
    }

    private func row(_ device: AccountPaired) -> some View {
        SettingsRow(title: device.name, subtitle: device.asked ? String(format: L10n.text("account.asked", fallback: "Say yes on %@"), device.name)
            : device.onlyHere ? L10n.text("account.scope.device", fallback: "Only this Mac") : nil) {
            Button(device.onlyHere ? L10n.text("account.trustEverywhere", fallback: "Trust on All My Devices") : AccountText.add) { actions.add(device) }
                .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                .disabled(!device.connected || device.asked || display.busy)
                .accessibilityLabel(String(format: L10n.text("account.add.label", fallback: "Add %@ to your list"), device.name))
        }
    }

    @ViewBuilder private var alerts: some View {
        // Above everything: it is the only way back when a device is stolen.
        if display.status.recovery == "unsaved" {
            alert(AccountText.saveKey) { button(L10n.text("account.show", fallback: "Show"), actions.showKey) }
        }
        if let name = display.invitedBy {
            alert(AccountText.again(name)) { button(L10n.text("account.answer", fallback: "Answer"), actions.openInvitation) }
        }
        if let box = display.deleted {
            alert(AccountText.deleted(box)) { button(L10n.text("account.answer", fallback: "Answer"), actions.openDeleted) }
        }
        ForEach(display.notices) { notice in
            alert(AccountText.notice(notice)) {
                if [.added, .left].contains(notice.kind), let member = display.members.first(where: { $0.id == notice.deviceID }) { removeButton(member) }
                if notice.kind == .left {
                    Button(L10n.text("account.keep", fallback: "Keep")) { actions.closeNotice(notice.id) }.buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                } else {
                    closeButton { actions.closeNotice(notice.id) }
                }
            }
        }
        if display.status.full {
            alert(L10n.text("account.alert.full", fallback: "Your list is full. Remove the device that is filling it, or start again with your recovery key.")) {
                button(AccountText.useKey, actions.useKey)
            }
        }
        if display.earlier {
            alert(L10n.text("account.alert.earlier", fallback: "This account still has your earlier list. Replace it?")) {
                button(L10n.text("account.alert.earlier.fix", fallback: "Replace It"), actions.replaceEarlier)
            }
        }
        if display.boxWaits {
            alert(L10n.text("account.alert.waits", fallback: "Sign in again to put your list in the account")) { button(AccountText.signIn, actions.finishBox) }
        }
        if display.boxGone {
            alert(L10n.text("account.alert.gone", fallback: "The account has no copy of your list")) {
                button(L10n.text("account.alert.gone.fix", fallback: "Make a New Copy"), actions.makeNewBox)
            }
        }
        if display.boxRefused {
            alert(L10n.text("account.alert.refused", fallback: "The account takes no changes from this Mac")) { button(AccountText.useKey, actions.useKey) }
        }
        if let problem = display.problem {
            alert(problem.text) { closeButton(actions.clearProblem) }
        }
    }

    private func removeButton(_ member: AccountMember) -> some View {
        Button(AccountText.remove) { removing = member }
            .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
            .accessibilityLabel(String(format: L10n.text("account.remove.label", fallback: "Remove %@"), member.name))
    }

    private func closeButton(_ action: @escaping () -> Void) -> some View {
        Button(PairingCopy.close, action: action).buttonStyle(PillButtonStyle(kind: .outline, height: 28))
    }

    private func button(_ title: String, _ action: @escaping () -> Void) -> some View {
        Button(title, action: action).buttonStyle(PillButtonStyle(kind: .tonal, height: 28)).disabled(display.busy)
    }

    private func alert<Content: View>(_ text: String, @ViewBuilder _ buttons: () -> Content) -> some View {
        AccountAlertRow(text: text, buttons: buttons())
    }
}

private struct AccountHairline: View {
    @Environment(\.brand) private var c
    var body: some View { Rectangle().fill(c.olv).frame(height: 1) }
}

private struct AccountAlertRow<Buttons: View>: View {
    let text: String
    let buttons: Buttons
    @Environment(\.brand) private var c

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "exclamationmark.circle.fill")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(c.tpi)
                .accessibilityHidden(true)
            RowText(title: text, subtitle: nil)
            buttons
        }
        .padding(.vertical, 8)
        .frame(minHeight: 44)
        .overlay(alignment: .top) { AccountHairline() }
        .transition(.opacity)
    }
}

// MARK: - Signing in

struct AccountSignInForm: View {
    let display: AccountDisplay
    let actions: AccountActions
    @Binding var mode: AccountMode
    var showStored: () -> Void = {}
    @State private var email = ""
    @State private var password = ""
    @Environment(\.brand) private var c

    var body: some View {
        VStack(spacing: 10) {
            Text(mode == .create ? L10n.text("account.create.title", fallback: "Get your devices back on a new phone")
                 : L10n.text("account.join.title", fallback: "Restore this Mac"))
                .font(BrandFont.heading(22))
                .foregroundStyle(c.on)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
                .padding(.bottom, 10)
            if display.hasServices, display.config.google {
                BrandSignInButton(title: AccountText.google, mark: GoogleMark()) { actions.google(mode) }
            }
            BrandSignInButton(title: L10n.text("account.tailscale", fallback: "Continue with Tailscale"), mark: TailscaleMark(color: c.on)) { actions.tailscale(mode) }
            if display.hasServices { emailForm.padding(.top, 10) }
            AccountProblemLine(problem: display.problem)
            links
        }
        .disabled(display.busy)
        .overlay(alignment: .bottom) { if display.busy { waiting } }
        .onChange(of: email.isEmpty) { empty in if !empty { actions.prepare() } }
    }

    @ViewBuilder private var emailForm: some View {
        AccountField(title: L10n.text("account.email", fallback: "Email"), text: $email, content: .username, submit: submit)
        AccountField(title: L10n.text("account.password", fallback: "Password"), text: $password, secure: true,
                     content: mode == .create ? nil : .password, submit: submit)
        if mode == .create, !password.isEmpty, !longEnough {
            Text(String(format: L10n.text("account.password.short", fallback: "At least %d characters"), display.config.shortestPassword))
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        Button(action: submit) {
            Text(mode == .create ? L10n.text("account.create", fallback: "Create Account") : AccountText.signIn).frame(maxWidth: .infinity)
        }
        .buttonStyle(PillButtonStyle(kind: .gradient, height: 38))
        .disabled(!ready)
    }

    private var links: some View {
        VStack(spacing: 8) {
            if !display.restoring {
                link(switchTitle) {
                    actions.clearProblem()
                    mode = mode == .create ? .join : .create
                }
            }
            if display.hasServices, mode == .join {
                link(L10n.text("account.forgot", fallback: "Forgot password")) { actions.resetPassword(email) }.disabled(!email.contains("@"))
            }
            Button(AccountText.stored, action: showStored)
                .buttonStyle(.plain)
                .font(BrandFont.body(13))
                .foregroundStyle(c.on2)
        }
        .padding(.top, 6)
    }

    private var switchTitle: String {
        if mode == .join { return L10n.text("account.first", fallback: "This is my first device") }
        return display.hasServices ? L10n.text("account.have", fallback: "I already have an account") : L10n.text("account.others", fallback: "Join my other devices")
    }

    private func link(_ title: String, _ action: @escaping () -> Void) -> some View {
        Button(title, action: action).buttonStyle(.plain).font(BrandFont.body(13, .semibold)).foregroundStyle(c.pri)
    }

    private var waiting: some View {
        HStack(spacing: 10) {
            ProgressView().controlSize(.small)
            Button(AccountText.cancel, action: actions.stopWaiting).buttonStyle(PillButtonStyle(kind: .outline, height: 28))
        }
        .padding(8)
        .background(Capsule().fill(c.s2))
        .transition(.opacity)
    }

    private var longEnough: Bool { password.count >= display.config.shortestPassword }
    private var ready: Bool { email.contains("@") && !password.isEmpty && (mode == .join || longEnough) }

    private func submit() {
        guard ready, !display.busy else { return }
        actions.submit(email, password, mode)
        password = ""
    }
}

struct AccountProblemLine: View {
    let problem: AccountProblem?
    @Environment(\.brand) private var c

    var body: some View {
        if let problem {
            Text(problem.text)
                .font(BrandFont.body(13))
                .foregroundStyle(c.warn)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .transition(.opacity)
                .accessibilityAddTraits(.isStaticText)
        }
    }
}

struct AccountField: View {
    let title: String
    @Binding var text: String
    var secure = false
    var content: NSTextContentType?
    var monospaced = false
    var submit: () -> Void = {}
    @FocusState private var focused: Bool
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        Group {
            if snapshot {
                // ImageRenderer cannot draw an AppKit text field: screenshots show its placeholder instead.
                Text(title).foregroundStyle(c.on2).frame(maxWidth: .infinity, alignment: .leading)
            } else if secure {
                SecureField(title, text: $text, prompt: Text(title).foregroundColor(c.on2))
            } else {
                TextField(title, text: $text, prompt: Text(title).foregroundColor(c.on2)).autocorrectionDisabled()
            }
        }
        .textFieldStyle(.plain)
        .textContentType(content)
        .font(monospaced ? .system(size: 14, weight: .medium, design: .monospaced) : BrandFont.body(14))
        .foregroundStyle(c.on)
        .focused($focused)
        .onSubmit(submit)
        .padding(.horizontal, 14)
        .frame(height: 40)
        .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(c.s1))
        .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(focused ? c.pri : c.ol, lineWidth: focused ? 2 : 1))
        .animation(reduce ? nil : BrandMotion.effects, value: focused)
        .contentShape(Rectangle())
        .onTapGesture { focused = true }
        .accessibilityLabel(title)
    }
}

struct BrandSignInButton<Mark: View>: View {
    let title: String
    let mark: Mark
    let action: () -> Void
    @State private var hovered = false
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                mark.frame(width: 20, height: 20).accessibilityHidden(true)
                Text(title).font(BrandFont.body(14, .semibold)).foregroundStyle(c.on).lineLimit(1).minimumScaleFactor(0.8)
            }
            .frame(maxWidth: .infinity)
            .frame(height: 38)
            .background(Capsule().fill(hovered ? c.s2 : c.s1))
            .overlay(Capsule().strokeBorder(c.ol, lineWidth: 1))
            .contentShape(Capsule())
        }
        .buttonStyle(PressScaleStyle())
        .onHover { hovered = $0 }
        .animation(reduce ? nil : BrandMotion.effects, value: hovered)
    }
}

/// Google's own mark, from its published file.
struct GoogleMark: View {
    private static let image = NSImage(data: Data("""
    <svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 18 18"><path fill="#4285F4" d="M17.64 9.2c0-.64-.06-1.25-.16-1.84H9v3.48h4.84a4.14 4.14 0 0 1-1.8 2.72v2.26h2.92c1.7-1.57 2.68-3.88 2.68-6.62z"/><path fill="#34A853" d="M9 18c2.43 0 4.47-.8 5.96-2.18l-2.92-2.26c-.8.54-1.84.86-3.04.86-2.34 0-4.32-1.58-5.03-3.7H.96v2.33A9 9 0 0 0 9 18z"/><path fill="#FBBC05" d="M3.97 10.72A5.41 5.41 0 0 1 3.68 9c0-.6.1-1.18.29-1.72V4.95H.96A9 9 0 0 0 0 9c0 1.45.35 2.83.96 4.05l3.01-2.33z"/><path fill="#EA4335" d="M9 3.58c1.32 0 2.51.45 3.44 1.35l2.58-2.58A8.97 8.97 0 0 0 9 0 9 9 0 0 0 .96 4.95l3.01 2.33C4.68 5.16 6.66 3.58 9 3.58z"/></svg>
    """.utf8))

    var body: some View {
        if let image = Self.image { Image(nsImage: image).resizable().interpolation(.high) }
    }
}

/// Tailscale's nine dots.
struct TailscaleMark: View {
    let color: Color

    var body: some View {
        Canvas { context, size in
            let step = size.width * 0.38, dot = size.width * 0.24
            for row in 0..<3 {
                for column in 0..<3 {
                    let full = row == 1 || row == 2 && column == 1
                    let rect = CGRect(x: CGFloat(column) * step, y: CGFloat(row) * step, width: dot, height: dot)
                    context.fill(Path(ellipseIn: rect), with: .color(color.opacity(full ? 1 : 0.4)))
                }
            }
        }
    }
}

// MARK: - What we store

struct AccountStoredSheet: View {
    let hasServices: Bool
    let close: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(AccountText.stored).font(BrandFont.heading(20)).foregroundStyle(c.on).accessibilityAddTraits(.isHeader)
            part("Tailscale", L10n.text("account.stored.tailscale", fallback: "Nothing. The list stays on your devices."))
            if hasServices {
                part(AccountText.title, L10n.text("account.stored.account", fallback: "Your email address, your sign-ins with their IP addresses, and one locked copy of your list of devices and their settings. We cannot open it."))
            }
            HStack {
                Spacer(minLength: 0)
                Button(PairingCopy.close, action: close).buttonStyle(PillButtonStyle(kind: .outline, height: 32)).keyboardShortcut(.cancelAction)
            }
        }
        .padding(24)
        .frame(width: 420)
        .background(c.isDark ? Color(hex: 0x0A101D) : c.bg)
    }

    private func part(_ title: String, _ text: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(BrandFont.body(13, .semibold)).foregroundStyle(c.on)
            Text(text).font(BrandFont.body(13)).foregroundStyle(c.on2).fixedSize(horizontal: false, vertical: true)
        }
    }
}
