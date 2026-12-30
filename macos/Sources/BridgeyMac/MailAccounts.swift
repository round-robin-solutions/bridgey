import CryptoKit
import Foundation
import Security

/*
 * Codes from email accounts (docs/codes-from-email.md, "Email accounts on this computer"): the mailboxes this Mac
 * watches itself, for codes the phone never notifies for. The watching is Rust (rust/mail, MailLibrary.swift); this
 * file keeps the accounts and their passwords.
 *
 * Not in the Keychain: without an Apple-issued certificate macOS would ask for the login password after every update
 * (docs/rr-mac-signing.md). Instead `mail-accounts-v1.json` sits next to the pairing file (folder 0700, file 0600,
 * left out of backups), and each password in it is sealed with a key the Secure Enclave made and never gives out, so
 * a copy of the file is of no use on another computer. No prompt, ever. A program running as this person can still
 * ask the Enclave, as it can read the pairing file; SECURITY.md says so.
 */

/// One mailbox, without its password.
struct MailAccount: Codable, Equatable, Identifiable {
    let id: String
    /// `MailProvider.id`.
    let provider: String
    var user: String
    var host: String
    var port: Int
    var paused = false

    static let maximum = 10
}

/// The key that seals the passwords: the Secure Enclave's, or a software one in tests.
protocol MailSealingKey {
    var publicKey: P256.KeyAgreement.PublicKey { get }
    /// What is written to the file. For the Enclave, a blob only this Mac's Enclave can use.
    var stored: Data { get }
    func sharedSecret(with key: P256.KeyAgreement.PublicKey) throws -> SharedSecret
}

struct EnclaveMailKey: MailSealingKey {
    private let key: SecureEnclave.P256.KeyAgreement.PrivateKey

    /// Usable once the Mac has been unlocked after starting, without Touch ID or a password.
    init?() {
        guard SecureEnclave.isAvailable,
              let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, .privateKeyUsage, nil),
              let key = try? SecureEnclave.P256.KeyAgreement.PrivateKey(accessControl: access) else { return nil }
        self.key = key
    }

    init?(stored: Data) {
        guard SecureEnclave.isAvailable, let key = try? SecureEnclave.P256.KeyAgreement.PrivateKey(dataRepresentation: stored) else { return nil }
        self.key = key
    }

    var publicKey: P256.KeyAgreement.PublicKey { key.publicKey }
    var stored: Data { key.dataRepresentation }
    func sharedSecret(with other: P256.KeyAgreement.PublicKey) throws -> SharedSecret { try key.sharedSecretFromKeyAgreement(with: other) }
}

/// A sealed password: a one-time public key and the ciphertext. Bound to its account.
enum MailSeal {
    private static func symmetricKey(_ secret: SharedSecret, account: String) -> SymmetricKey {
        secret.hkdfDerivedSymmetricKey(using: SHA256.self, salt: Data("bridgey-mail-v1".utf8), sharedInfo: Data(account.utf8), outputByteCount: 32)
    }

    static func seal(_ text: String, account: String, key: MailSealingKey) throws -> String {
        let once = P256.KeyAgreement.PrivateKey()
        let shared = try once.sharedSecretFromKeyAgreement(with: key.publicKey)
        let box = try ChaChaPoly.seal(Data(text.utf8), using: symmetricKey(shared, account: account))
        return once.publicKey.x963Representation.base64EncodedString() + "." + box.combined.base64EncodedString()
    }

    static func open(_ sealed: String, account: String, key: MailSealingKey) -> String? {
        let parts = sealed.split(separator: ".").compactMap { Data(base64Encoded: String($0)) }
        guard parts.count == 2, let once = try? P256.KeyAgreement.PublicKey(x963Representation: parts[0]),
              let shared = try? key.sharedSecret(with: once), let box = try? ChaChaPoly.SealedBox(combined: parts[1]),
              let data = try? ChaChaPoly.open(box, using: symmetricKey(shared, account: account)) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}

final class MailAccountStore {
    static let fileName = "mail-accounts-v1.json"

    /// How new and stored sealing keys are made. Tests pass a software key, or none.
    struct Keys {
        var create: () -> MailSealingKey?
        var restore: (Data) -> MailSealingKey?
        /// This Mac has no Secure Enclave: passwords are kept as they are, and the sheet says so before one is saved.
        /// With one, a key that cannot be made means the account is not saved.
        var plain = false

        static let enclave = Keys(create: { EnclaveMailKey() }, restore: { EnclaveMailKey(stored: $0) }, plain: !SecureEnclave.isAvailable)
        static let none = Keys(create: { nil }, restore: { _ in nil }, plain: true)
    }

    private struct Entry: Codable {
        var account: MailAccount
        /// Sealed with the file's key; exactly one of the two is set.
        var sealed: String?
        /// Only on a Mac without a Secure Enclave.
        var secret: String?
    }

    /// An entry that does not decode is dropped on its own.
    private struct Lossy: Decodable {
        let entry: Entry?
        init(from decoder: Decoder) throws { entry = try? Entry(from: decoder) }
    }

    private struct Reading: Decodable {
        let version: Int
        let key: Data?
        let accounts: [Lossy]
    }

    private struct Writing: Encodable {
        let version = 1
        let key: Data?
        let accounts: [Entry]
    }

    private let directory: URL
    private let keys: Keys
    private var key: MailSealingKey?
    /// The file's key as stored, kept as it is while it cannot be used, so writing never throws it away.
    private var storedKey: Data?
    private var entries: [Entry] = []

    var fileURL: URL { directory.appendingPathComponent(Self.fileName) }
    var accounts: [MailAccount] { entries.map(\.account) }
    /// Passwords are saved unencrypted here (`Keys.plain`).
    var savesPlainText: Bool { keys.plain }

    init(directory: URL = MacPairingStore.defaultDirectory, keys: Keys = .enclave) {
        self.directory = directory
        self.keys = keys
        load()
    }

    /// The password, or nil when it cannot be opened (the file came from another Mac): it has to be typed again.
    func secret(_ id: String) -> String? {
        guard let entry = entries.first(where: { $0.account.id == id }) else { return nil }
        if let sealed = entry.sealed { return key.flatMap { MailSeal.open(sealed, account: id, key: $0) } }
        return entry.secret
    }

    /// Adds an account, or replaces the one with the same ID.
    @discardableResult
    func save(_ account: MailAccount, secret: String) -> Bool {
        guard let entry = entry(account, secret: secret) else { return false }
        var next = entries
        if let index = next.firstIndex(where: { $0.account.id == account.id }) {
            next[index] = entry
        } else {
            guard next.count < MailAccount.maximum else { return false }
            next.append(entry)
        }
        return write(next)
    }

    func setPaused(_ paused: Bool, id: String) {
        var next = entries
        guard let index = next.firstIndex(where: { $0.account.id == id }), next[index].account.paused != paused else { return }
        next[index].account.paused = paused
        write(next)
    }

    /// The account and its password go; with the last one, the file.
    func remove(_ id: String) {
        let next = entries.filter { $0.account.id != id }
        if next.isEmpty {
            entries = []
            key = nil
            storedKey = nil
            unlink(fileURL.path)
        } else {
            write(next)
        }
    }

    private func entry(_ account: MailAccount, secret: String) -> Entry? {
        if key == nil { key = keys.create() }
        guard let key else { return keys.plain ? Entry(account: account, sealed: nil, secret: secret) : nil }
        guard let sealed = try? MailSeal.seal(secret, account: account.id, key: key) else { return nil }
        return Entry(account: account, sealed: sealed, secret: nil)
    }

    private func load() {
        do {
            try PairingFile.prepareDirectory(directory)
            PairingFile.removeStaleTemporaryFiles(in: directory, for: Self.fileName)
            guard let data = try PairingFile.readIfPresent(fileURL) else { return }
            let file = try JSONDecoder().decode(Reading.self, from: data)
            guard file.version == 1 else { throw PairingFileError.unsupportedVersion(file.version) }
            entries = file.accounts.compactMap(\.entry)
            // With a key this Mac cannot use, `secret` says nil, and the next saved password makes a new key.
            storedKey = file.key
            key = file.key.flatMap(keys.restore)
        } catch {
            // Never the content, only that it could not be read. The accounts can be added again.
            BridgeyLog.notifications.error("mail accounts unreadable")
        }
    }

    @discardableResult
    private func write(_ next: [Entry]) -> Bool {
        do {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys]
            try PairingFile.prepareDirectory(directory)
            try PairingFile.writeAtomically(try encoder.encode(Writing(key: key?.stored ?? storedKey, accounts: next)), to: fileURL)
            entries = next
            return true
        } catch {
            BridgeyLog.notifications.error("mail accounts not saved")
            return false
        }
    }
}
