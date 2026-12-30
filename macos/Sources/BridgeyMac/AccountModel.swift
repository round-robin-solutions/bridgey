import Foundation

/*
 * What the account screens show: where this Mac's own sign-in is, what it is being asked, and why something stopped. Plain
 * values, so the views and tests need no service, no list and no other device.
 */

enum AccountMode: Equatable {
    /// The first device, or a new account.
    case create
    /// The person's other devices are on a list already.
    case join
}

/// One window at a time: this Mac's own way onto a list, and its recovery key.
enum AccountStep: Equatable {
    case signIn(AccountMode)
    case verify(email: String)
    case resetSent(email: String)
    case tailscale(TailscaleSetupDisplay)
    /// The key itself, in memory for this screen only. Nothing leads past it but its last four characters.
    case key(String)
    case replaceKey
    /// Without the present key, or with the first one of a Tailscale list, the list starts again.
    case newList(first: Bool)
    /// The service wants the password or Google once more.
    case signInAgain
    /// What the device being removed added: nothing is removed before the answer.
    case brought(AccountNamed, [AccountNamed])
    /// It is off the list, and still signed in.
    case signOutOthers
    /// Found with the recovery key: the box goes back first, on a yes.
    case deleted(AccountDeletedBox)
    case addPaired([AccountPaired])
    case waiting(AccountVia)
    case code(PairingPrompt)
    case finishing(String)
    case enterKey
    case review(AccountReview)
    /// On the list, but no computer has checked it on Tailscale yet.
    case unchecked
    case done(onlyOne: Bool)
    case deleteAccount
    case failed(AccountProblem)
}

enum AccountVia: String { case account, tailscale }

/// What a recovery key opened, before anything is changed.
struct AccountReview: Equatable {
    var devices: [AccountNamed]
    /// Taken off, by whomever: a thief may have done it, so they can come along to a list started again.
    var removed: [AccountNamed] = []
    /// They claim the ID of a device this Mac knows with another key: they cannot come along.
    var doubles: [AccountNamed] = []
    var lastChange: Date?
    /// Starts the list again with this Mac and the devices ticked. The others have to join again.
    var clean = false
}

/// A question about another device, or from one.
enum AccountAsk: Equatable {
    /// A new device asks through the service. It has no name until the two have met.
    case request(id: String, platform: String)
    case code(PairingPrompt)
    /// Paired with a code a moment ago, and now it asks to join.
    case join(AccountPeer, name: String, platform: String, via: AccountVia)
    /// A listed device offers its list to this Mac.
    case invited(AccountPeer, name: String, via: AccountVia)
    /// A device of this very list started another one. A thief can do that too, so this never comes up by itself.
    case again(AccountPeer, name: String, via: AccountVia)
    case deleted(AccountDeletedBox)
    case finishing(String)
    case failed(AccountProblem)

    /// One question, for as long as it is the same one: what was chosen for a device never carries over to the next.
    var identity: String {
        switch self {
        case let .request(id, _): id
        case let .code(prompt): prompt.token
        case let .join(peer, _, _, _), let .invited(peer, _, _), let .again(peer, _, _): peer.id
        case let .deleted(box): box.revision
        case .finishing: "finishing"
        case .failed: "failed"
        }
    }
}

enum AccountScope: String { case all, device }

/// A device of the person's own on Tailscale that runs Bridgey and is not paired. The person picks the one in their hand.
struct AccountNear: Equatable, Identifiable {
    let address: String
    let name: String
    var id: String { address }
}

/// A paired device that is not on the list.
struct AccountPaired: Equatable, Identifiable {
    let id: String
    let name: String
    var platform = ""
    var connected = false
    /// Trusted by this Mac only, chosen when it joined.
    var onlyHere = false
    /// Its person has been asked.
    var asked = false
}

/// Why something stopped: one sentence, and at most one thing to do about it.
enum AccountProblem: Error, Equatable {
    enum Fix { case tryAgain, turnOnConnect, signOut, useKey }

    case offline, unavailable, wrongPassword, wrongCode, refused, slowDown, emailLimit
    case keyLength, keyCharacters, keyCheck, wrongKey, noBox
    case expired, declined, noAnswer, requestWaiting, requestsBlocked
    case pairing(String)
    case notListed(String)
    case tailscaleRefused(String)
    case needsConnect, otherList, otherAccount, signInFirst, newer, unreadable, notSaved, full, removeFirst, controlled, noLock, other

    init(_ fault: AccountFault) {
        switch fault {
        case .offline: self = .offline
        case .unavailable: self = .unavailable
        case .wrongPassword: self = .wrongPassword
        case .wrongCode: self = .wrongCode
        case .refused: self = .refused
        case .slowDown: self = .slowDown
        case .emailLimit: self = .emailLimit
        case .noBox: self = .noBox
        case .notFound, .answered: self = .expired
        case .requestWaiting: self = .requestWaiting
        case .requestsBlocked: self = .requestsBlocked
        case .otherAccount: self = .otherAccount
        case .signInAgain, .signedOut: self = .signInFirst
        case .changed, .notWriter, .other: self = .other
        }
    }

    /// The shared code's word for it.
    init(core error: String) {
        switch error {
        case "length": self = .keyLength
        case "characters": self = .keyCharacters
        case "check": self = .keyCheck
        case "wrong_key": self = .wrongKey
        case "other_list", "cannot_open": self = .otherList
        case "newer": self = .newer
        case "state": self = .unreadable
        case "not_saved": self = .notSaved
        case "full", "too_many": self = .full
        case "remove_first": self = .removeFirst
        case "expired": self = .expired
        default: self = .other
        }
    }

    var text: String {
        switch self {
        case .offline: L10n.text("account.problem.offline", fallback: "This Mac is offline.")
        case .unavailable: L10n.text("account.problem.unavailable", fallback: "The account service is not answering.")
        case .wrongPassword: L10n.text("account.problem.password", fallback: "Wrong email or password.")
        case .wrongCode: L10n.text("account.problem.code", fallback: "That code is wrong or has expired.")
        case .refused: L10n.text("account.problem.refused", fallback: "This address cannot sign in to Bridgey.")
        case .slowDown: L10n.text("account.problem.slow", fallback: "Too many tries. Wait a minute.")
        case .emailLimit: L10n.text("account.problem.emails", fallback: "No more emails can be sent today. Use Google, or try tomorrow.")
        case .keyLength: L10n.text("account.problem.key.length", fallback: "A recovery key has 28 characters.")
        case .keyCharacters: L10n.text("account.problem.key.characters", fallback: "A recovery key has only letters and numbers, and no U.")
        case .keyCheck: L10n.text("account.problem.key.check", fallback: "One of the characters is wrong.")
        case .wrongKey: L10n.text("account.problem.key.wrong", fallback: "This key does not open this account.")
        case .noBox: L10n.text("account.problem.noBox", fallback: "This account has no devices to restore from.")
        case .expired: L10n.text("account.problem.expired", fallback: "The request has expired.")
        case .declined: L10n.text("account.problem.declined", fallback: "The request was declined.")
        case .noAnswer: L10n.text("account.problem.noAnswer", fallback: "No device answered.")
        case .requestWaiting: L10n.text("account.problem.waiting", fallback: "Another device is asking to join. Finish that first.")
        case .requestsBlocked: L10n.text("account.problem.blocked", fallback: "A request was declined, so new ones are blocked for a day.")
        case let .pairing(text): text
        case let .notListed(name): String(format: L10n.text("account.problem.notListed", fallback: "%@ is not on your list."), name)
        case let .tailscaleRefused(name): String(format: L10n.text("account.problem.otherPerson", fallback: "Tailscale does not know %@ as yours."), name)
        case .needsConnect: L10n.text("account.problem.connect", fallback: "Connect away from home is off.")
        case .otherList: L10n.text("account.problem.otherList", fallback: "This account belongs to other devices.")
        case .otherAccount: L10n.text("account.problem.otherAccount", fallback: "That is another account.")
        case .signInFirst: L10n.text("account.problem.signIn", fallback: "Sign in to your account first.")
        case .newer: L10n.text("account.problem.newer", fallback: "Update Bridgey on this Mac.")
        case .unreadable: L10n.text("account.problem.unreadable", fallback: "Bridgey cannot read this Mac\u{2019}s account file.")
        case .notSaved: L10n.text("account.problem.notSaved", fallback: "Nothing could be saved on this Mac.")
        case .full: L10n.text("account.problem.full", fallback: "Your list is full. Remove a device first.")
        case .removeFirst: L10n.text("account.problem.removeFirst", fallback: "Remove the old one first.")
        case .controlled: L10n.text("account.problem.controlled", fallback: "Stop remote control of this Mac first.")
        case .noLock: L10n.text("account.problem.noLock", fallback: "This Mac needs a login password first.")
        case .other: L10n.text("account.problem.other", fallback: "Something went wrong.")
        }
    }

    var fix: Fix? {
        switch self {
        case .needsConnect: .turnOnConnect
        case .otherList: .signOut
        case .requestsBlocked: .useKey
        case .noBox, .otherAccount, .signInFirst, .newer, .unreadable, .full, .removeFirst, .controlled, .noLock: nil
        default: .tryAgain
        }
    }
}

/// What to change in the pairing records so that they match the list (docs/protocol.md "Accounts"). Pure: the rules a
/// removed device and a changed key depend on.
struct AccountTrustPlan: Equatable {
    /// Forgotten first, before anything is added.
    var forget: [String] = []
    var add: [AccountMember] = []
    var mark: [String] = []
    var unmark: [String] = []
    /// Listed with another key than the one a person confirmed here: nothing changes until it is paired again.
    var differs: [AccountMember] = []
    /// The removals that count as carried out once `forget` is.
    var removals: Set<String> = []

    /// The removal itself where the answer names it: a device paired again here may be added and removed again while this Mac is
    /// off, and that removal counts too.
    static func tag(_ peer: AccountPeer, _ trust: AccountTrust) -> String { trust.removals[peer] ?? "\(peer.id) \(peer.key)" }

    /// The connection with this device ends when the plan is carried out, so what there is to tell it goes out first.
    func ends(_ id: String, _ trust: AccountTrust, records: [MacTrustedDevice]) -> Bool {
        guard let record = records.first(where: { $0.id.lowercased() == id }) else { return !trust.knows(id) }
        return forget.contains(record.id)
    }

    static func make(_ trust: AccountTrust, records: [MacTrustedDevice], done: Set<String>) -> AccountTrustPlan {
        var plan = AccountTrustPlan()
        plan.removals = done
        let records = Dictionary(records.map { ($0.id.lowercased(), $0) }, uniquingKeysWith: { first, _ in first })
        let members = Dictionary(trust.others.map { ($0.peer, $0) }, uniquingKeysWith: { first, _ in first })
        func same(_ record: MacTrustedDevice, _ peer: AccountPeer) -> Bool {
            guard let a = Data(base64Encoded: record.identityKey), let b = Data(base64Encoded: peer.key) else { return false }
            return a == b
        }
        for peer in trust.removed {
            if members[peer] != nil {
                // Added again since: a later removal counts afresh.
                plan.removals.remove(tag(peer, trust))
            } else if plan.removals.insert(tag(peer, trust)).inserted, let record = records[peer.id], same(record, peer) {
                plan.forget.append(record.id)
            }
        }
        for member in trust.others {
            guard let record = records[member.id] else {
                plan.add.append(member)
                continue
            }
            if plan.forget.contains(record.id) { continue }
            if !same(record, member.peer) {
                plan.differs.append(member)
            } else if !record.isGuest, record.account != true {
                plan.mark.append(record.id)
            }
        }
        let listed = Set(trust.others.map(\.id))
        for record in records.values.sorted(by: { $0.id < $1.id }) where record.account == true && !listed.contains(record.id.lowercased()) {
            if plan.forget.contains(record.id) { continue }
            if record.listed == true { plan.forget.append(record.id) } else { plan.unmark.append(record.id) }
        }
        return plan
    }
}
