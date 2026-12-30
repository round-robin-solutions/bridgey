import CryptoKit
import Foundation

/*
 * What this Mac keeps for its account or Tailscale list (docs/protocol.md "Accounts"): `account-v1.json`, next to the
 * pairing file and kept the same way (folder 0700, file 0600, atomic writes, out of Time Machine). No Keychain, so no
 * question after an update (docs/rr-mac-signing.md).
 *
 * `state` is the shared code's own and opaque here. It holds the box key, and is kept as the identity key is. The sign-in
 * tokens open the account from any computer, so they are sealed with a Secure Enclave key, like a mailbox password.
 */

/// The sign-in's long-lived tokens. Never logged, never shown.
struct AccountTokens: Codable, Equatable {
    var refresh: String
    /// Says whose sign-in this is, so that signing in again stays with the same account.
    var id: String?
}

/// Something that happened on the list without this Mac's person doing it here: shown until it is closed.
struct AccountNotice: Codable, Equatable, Identifiable {
    enum Kind: String, Codable { case added, conflict, wentBack, newer, restarted, left }
    var id: String
    var kind: Kind
    var deviceID: String?
    var name = ""
    /// Who added it. With `left`, that device has taken itself off since, and this one is still listed.
    var by: String?
}

/// Everything in the file but the sealed tokens.
struct AccountRecord: Codable, Equatable {
    var state: String?
    var email: String?
    /// The person signs in with Google, so this app has no password to confirm with.
    var google = false
    /// The box as this Mac last read or wrote it, for `If-None-Match`.
    var revision: String?
    /// Devices trusted by this Mac only, chosen when they joined.
    var onlyHere: [String] = []
    /// Removals carried out already, each by its own ID. The list names every removed device for good, and a device the person
    /// pairs again with a code must not be dropped a second time.
    var removals: [String] = []
    var notices: [AccountNotice] = []
    /// When the box last lacked entries it had before (ms).
    var wentBackAt: Int64?
    /// When the person last gave their password or used Google here (ms). A refresh never changes it.
    var signedInAt: Int64?
    /// This Mac started a list of its own, and the account still has the box of the one before.
    var replacesBox = false
    /// When the reminder to save the recovery key was last shown (ms).
    var remindedAt: Int64?

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        state = try c.decodeIfPresent(String.self, forKey: .state)
        email = try c.decodeIfPresent(String.self, forKey: .email)
        google = try c.decodeIfPresent(Bool.self, forKey: .google) ?? false
        revision = try c.decodeIfPresent(String.self, forKey: .revision)
        onlyHere = try c.decodeIfPresent([String].self, forKey: .onlyHere) ?? []
        removals = try c.decodeIfPresent([String].self, forKey: .removals) ?? []
        // A kind a later version added is dropped on its own, and never costs the state.
        notices = (try? c.decodeIfPresent([AccountNotice].self, forKey: .notices)) ?? []
        wentBackAt = try c.decodeIfPresent(Int64.self, forKey: .wentBackAt)
        signedInAt = try c.decodeIfPresent(Int64.self, forKey: .signedInAt)
        replacesBox = try c.decodeIfPresent(Bool.self, forKey: .replacesBox) ?? false
        remindedAt = try c.decodeIfPresent(Int64.self, forKey: .remindedAt)
    }
}

final class AccountStore {
    static let fileName = "account-v1.json"
    private static let label = "account"

    private struct File: Codable {
        var version = 1
        var record: AccountRecord
        /// The sealing key as the Enclave stores it, and the tokens sealed with it.
        var key: Data?
        var sealed: String?
        /// Only on a Mac without a Secure Enclave.
        var tokens: AccountTokens?
    }

    private let directory: URL
    private let keys: MailAccountStore.Keys
    private var file = File(record: AccountRecord())
    private var key: MailSealingKey?
    /// There is a file this version cannot read. It is kept as it is, and nothing is written over it.
    private(set) var unreadable = false

    var fileURL: URL { directory.appendingPathComponent(Self.fileName) }
    var record: AccountRecord { file.record }

    init(directory: URL = MacPairingStore.defaultDirectory, keys: MailAccountStore.Keys = .enclave) {
        self.directory = directory
        self.keys = keys
        load()
    }

    /// Changes the record and writes it. False: nothing changed, here or on disk.
    @discardableResult
    func update(_ change: (inout AccountRecord) -> Void) -> Bool {
        var next = file
        change(&next.record)
        return next.record == file.record ? !unreadable : write(next)
    }

    /// Nil without a sign-in, or when the sealed tokens came from another Mac.
    var tokens: AccountTokens? {
        if let sealed = file.sealed {
            guard let key, let text = MailSeal.open(sealed, account: Self.label, key: key) else { return nil }
            return try? JSONDecoder().decode(AccountTokens.self, from: Data(text.utf8))
        }
        return file.tokens
    }

    @discardableResult
    func setTokens(_ tokens: AccountTokens?) -> Bool {
        var next = file
        next.sealed = nil
        next.tokens = nil
        if let tokens {
            if key == nil { key = keys.create() }
            if let key {
                guard let data = try? JSONEncoder().encode(tokens),
                      let sealed = try? MailSeal.seal(String(decoding: data, as: UTF8.self), account: Self.label, key: key) else { return false }
                next.sealed = sealed
            } else if keys.plain {
                next.tokens = tokens
            } else {
                // This Mac has an Enclave that made no key: nothing is kept unsealed in silence.
                return false
            }
        }
        next.key = next.sealed == nil ? nil : key?.stored
        return write(next)
    }

    private func load() {
        do {
            try PairingFile.prepareDirectory(directory)
            PairingFile.removeStaleTemporaryFiles(in: directory, for: Self.fileName)
            guard let data = try PairingFile.readIfPresent(fileURL) else { return }
            let read = try JSONDecoder().decode(File.self, from: data)
            guard read.version == 1 else { throw PairingFileError.unsupportedVersion(read.version) }
            file = read
            key = read.key.flatMap(keys.restore)
            PairingFile.excludeFromBackup(fileURL)
        } catch {
            unreadable = true
            // Never the content, only that it could not be read.
            BridgeyLog.pairing.error("account file unreadable")
        }
    }

    private func write(_ next: File) -> Bool {
        guard !unreadable else { return false }
        do {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys]
            try PairingFile.prepareDirectory(directory)
            try PairingFile.writeAtomically(try encoder.encode(next), to: fileURL)
            file = next
            return true
        } catch {
            BridgeyLog.pairing.error("account file not saved")
            return false
        }
    }
}
