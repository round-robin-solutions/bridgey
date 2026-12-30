import AppKit
import Foundation

/*
 * Contacts and call history kept on this Mac, one way from each phone that allows it: names on messages, calls and
 * notifications that carry only a number, and the Calls window and new-message search with the phone away. Two switches,
 * each needed on both devices. When the phone says it may be read, and after each change, pages load from the last cursor
 * until there are no more; photos follow, eight at a time. A copy goes at once when its switch goes off on either device,
 * when the phone may not read it any more, and when the phone is forgotten. The transport is a closure, so the logic is
 * tested without a phone. Names and numbers are never logged. rust/client/src/phonebook.rs follows the same rules.
 */
@MainActor
final class Phonebook: ObservableObject {
    static let requestTimeout: TimeInterval = 15
    /// After rate_limited, the phone's window has passed.
    static let rateWait: TimeInterval = 10
    static let maximumPages = 400
    static let photosPerSave = 80

    /// Changes when any phone's contacts or history do (cheap to watch).
    @Published private(set) var revision = 0

    var send: (_ phoneID: String, _ kind: String, _ payload: [String: Any]) -> Bool = { _, _, _ in false }
    /// This Mac's switch for that phone.
    var isOn: (_ phoneID: String, _ book: PhonebookBook) -> Bool = { _, _ in false }
    /// On for each other at both ends, and the phone is connected.
    var isAvailable: (_ phoneID: String, _ book: PhonebookBook) -> Bool = { _, _ in false }
    /// A phone's contacts changed or went: names elsewhere read again.
    var onNamesChanged: (_ phoneID: String) -> Void = { _ in }
    var schedule: (TimeInterval, @escaping @MainActor () -> Void) -> Void = { delay, work in
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { MainActor.assumeIsolated { work() } }
    }
    var newRequestID: () -> String = { UUID().uuidString.lowercased() }

    /// Where one book's sync stands.
    private struct Run {
        var access: DialerAccess?
        var pending: String?
        var syncing = false
        var pages = 0
        /// The phone changed again while this ran.
        var again = false
        /// The phone answered reset in this run already.
        var reset = false
        /// Delete now: nothing is copied again until the phone next connects.
        var paused = false
    }

    private struct PhoneData {
        var contacts = KeptContacts()
        var history = KeptHistory()
        var photos: [Int: KeptPhoto] = [:]
        var runs: [PhonebookBook: Run] = [:]
        /// In list order, and by number; rebuilt after a change.
        var order: [KeptContact]?
        var names: [String: String] = [:]
        var photoRequest: (id: String, contacts: [Int])?
        /// Asked for in this session and not on the phone.
        var noPhoto: Set<Int> = []
        var unsavedPhotos = 0
    }

    private let store: PhonebookStore
    private var phones: [String: PhoneData] = [:]
    private var saves: Set<String> = []
    private let images = NSCache<NSString, NSImage>()

    init(store: PhonebookStore = PhonebookStore()) {
        self.store = store
    }

    // MARK: What the windows ask

    /// There is a copy of that book here.
    func keeps(_ phoneID: String, _ book: PhonebookBook) -> Bool {
        guard isOn(phoneID, book) else { return false }
        ensureLoaded(phoneID)
        return cursor(phoneID, book) != nil
    }

    /// The contact's name for a number, from this phone's own contacts.
    func name(for address: String, phoneID: String) -> String? {
        guard let key = phonebookNumberKey(address), isOn(phoneID, .contacts) else { return nil }
        ensureLoaded(phoneID)
        _ = ordered(phoneID)
        return phones[phoneID]?.names[key]
    }

    /// The contacts kept here that match, starred first.
    func search(_ query: String, phoneID: String, limit: Int) -> [KeptContact] {
        guard isOn(phoneID, .contacts) else { return [] }
        ensureLoaded(phoneID)
        var found: [KeptContact] = []
        for contact in ordered(phoneID) where phonebookMatches(query, name: contact.name, numbers: contact.numbers.map(\.address)) {
            found.append(contact)
            if found.count >= limit { break }
        }
        return found
    }

    /// The number of the one contact with exactly this name, when it has just one; nil when it is not certain.
    func onlyNumber(of name: String, phoneID: String) -> String? {
        let same = search(name, phoneID: phoneID, limit: PhonebookLimits.contacts).filter { $0.name.caseInsensitiveCompare(name) == .orderedSame }
        return same.count == 1 && same[0].numbers.count == 1 ? same[0].numbers[0].address : nil
    }

    /// The calls kept here, newest first, with the contact's name where a call has none.
    func recents(_ phoneID: String) -> [RecentCall] {
        guard isOn(phoneID, .history) else { return [] }
        ensureLoaded(phoneID)
        return named(phones[phoneID]?.history.newest.map(\.recent) ?? [], phoneID: phoneID)
    }

    /// The same calls with the contact's name where one has none.
    func named(_ calls: [RecentCall], phoneID: String) -> [RecentCall] {
        guard isOn(phoneID, .contacts) else { return calls }
        return calls.map { call in
            guard call.name == nil, let name = name(for: call.address, phoneID: phoneID) else { return call }
            var copy = call
            copy.name = name
            return copy
        }
    }

    func photo(_ contactID: Int, phoneID: String) -> NSImage? {
        guard isOn(phoneID, .contacts) else { return nil }
        ensureLoaded(phoneID)
        guard let kept = phones[phoneID]?.photos[contactID] else { return nil }
        let key = "\(phoneID)|\(contactID)|\(kept.photo)" as NSString
        if let image = images.object(forKey: key) { return image }
        guard let image = NSImage(data: kept.data) else { return nil }
        images.setObject(image, forKey: key)
        return image
    }

    // MARK: Lifecycle

    /// A switch here or on the phone may have changed: a copy that is not allowed any more goes, in memory and on disk.
    /// `phoneAllows`: the phone's latest map, or nil while it is away (then only this Mac's own switch counts).
    func policyChanged(_ phoneID: String, phoneAllows: ((PhonebookBook) -> Bool)?) {
        for book in PhonebookBook.allCases {
            if !isOn(phoneID, book) {
                delete(phoneID, book)
                phones[phoneID]?.runs[book] = nil
            } else if let phoneAllows, !phoneAllows(book) {
                delete(phoneID, book)
            }
        }
    }

    /// Delete now. A new copy starts when the phone next connects, unless the switch is turned off.
    func deleteNow(_ phoneID: String, _ book: PhonebookBook) {
        ensureLoaded(phoneID)
        let connected = isAvailable(phoneID, book)
        delete(phoneID, book)
        phones[phoneID]?.runs[book] = Run(paused: connected)
    }

    func forget(_ phoneID: String) {
        for book in PhonebookBook.allCases { delete(phoneID, book) }
        phones.removeValue(forKey: phoneID)
    }

    /// Reset.
    func deleteAll() {
        let known = Array(phones.keys)
        phones.removeAll()
        saves.removeAll()
        images.removeAllObjects()
        store.deleteAll()
        revision += 1
        known.forEach(onNamesChanged)
    }

    /// The session ended: requests in flight are dropped; the copy stays.
    func disconnected(_ phoneID: String) {
        guard phones[phoneID] != nil else { return }
        flush()
        phones[phoneID]?.runs = [:]
        phones[phoneID]?.photoRequest = nil
        phones[phoneID]?.noPhoto = []
        revision += 1
    }

    private func delete(_ phoneID: String, _ book: PhonebookBook) {
        let had = cursor(phoneID, book) != nil
        clear(phoneID, book)
        if let run = phones[phoneID]?.runs[book] { phones[phoneID]?.runs[book] = Run(access: run.access, paused: run.paused) }
        saves.remove(saveKey(phoneID, book))
        store.delete(phoneID, book)
        guard had else { return }
        revision += 1
        if book == .contacts { onNamesChanged(phoneID) }
    }

    private func clear(_ phoneID: String, _ book: PhonebookBook) {
        guard phones[phoneID] != nil else { return }
        switch book {
        case .contacts:
            phones[phoneID]?.contacts = KeptContacts()
            phones[phoneID]?.photos = [:]
            phones[phoneID]?.order = nil
            phones[phoneID]?.names = [:]
            phones[phoneID]?.photoRequest = nil
            phones[phoneID]?.noPhoto = []
            phones[phoneID]?.unsavedPhotos = 0
            images.removeAllObjects()
        case .history:
            phones[phoneID]?.history = KeptHistory()
        }
    }

    private func ensureLoaded(_ phoneID: String) {
        guard phones[phoneID] == nil else { return }
        var phone = PhoneData()
        if isOn(phoneID, .contacts), let kept = store.contacts(phoneID) {
            phone.contacts = kept
            phone.photos = store.photos(phoneID).filter { kept.contacts[$0.key]?.photo != nil }
        }
        if isOn(phoneID, .history), let kept = store.history(phoneID) { phone.history = kept }
        phones[phoneID] = phone
    }

    private func cursor(_ phoneID: String, _ book: PhonebookBook) -> String? {
        book == .contacts ? phones[phoneID]?.contacts.cursor : phones[phoneID]?.history.cursor
    }

    private func ordered(_ phoneID: String) -> [KeptContact] {
        guard let phone = phones[phoneID] else { return [] }
        if let order = phone.order { return order }
        let order = phonebookOrder(phone.contacts.contacts.values)
        var names: [String: String] = [:]
        for contact in order {
            // A number two people share goes to the first in the list.
            for key in contact.numbers.compactMap({ phonebookNumberKey($0.address) }) where names[key] == nil { names[key] = contact.name }
        }
        phones[phoneID]?.order = order
        phones[phoneID]?.names = names
        return order
    }

    // MARK: Receiving

    /// One decrypted contacts.* or calllog.* plaintext from the phone; malformed ones are dropped.
    func receive(kind: String, data: Data, from phoneID: String) {
        guard let limit = PhonebookLimits.incoming(kind), data.count <= limit else { return }
        let book = PhonebookBook.of(kind: kind)
        guard isAvailable(phoneID, book) else { return }
        ensureLoaded(phoneID)
        switch kind {
        case PhonebookKinds.contactsStatus, PhonebookKinds.callsStatus:
            guard let access = decodePhonebookStatus(data) else { return }
            // The phone may not read them any more, so this Mac does not keep them either.
            if access != .on { delete(phoneID, book) }
            phones[phoneID]?.runs[book, default: Run()].access = access
            if access == .on { start(phoneID, book) }
        case PhonebookKinds.contactsChanged, PhonebookKinds.callsChanged:
            if book == .contacts { phones[phoneID]?.noPhoto = [] }
            start(phoneID, book)
        case PhonebookKinds.contactsPage:
            guard let page = decodePhonebookContactsPage(data) else { return }
            arrived(phoneID, book, requestID: page.requestID, cursor: page.cursor, more: page.more, reset: page.reset, error: page.error) {
                self.phones[phoneID]?.contacts.apply(page)
                self.phones[phoneID]?.order = nil
                self.prunePhotos(phoneID)
            }
        case PhonebookKinds.callsPage:
            guard let page = decodePhonebookCallsPage(data) else { return }
            arrived(phoneID, book, requestID: page.requestID, cursor: page.cursor, more: page.more, reset: page.reset, error: page.error) {
                self.phones[phoneID]?.history.apply(page)
            }
        case PhonebookKinds.contactsPhotosResult:
            if let result = decodePhonebookPhotosResult(data) { photosArrived(result, from: phoneID) }
        default:
            break
        }
    }

    /// Photos of contacts that went or have none now.
    private func prunePhotos(_ phoneID: String) {
        guard let phone = phones[phoneID] else { return }
        let kept = phone.photos.filter { phone.contacts.contacts[$0.key]?.photo != nil }
        phones[phoneID]?.unsavedPhotos += phone.photos.count - kept.count
        phones[phoneID]?.photos = kept
    }

    // MARK: Syncing

    private func start(_ phoneID: String, _ book: PhonebookBook) {
        guard isAvailable(phoneID, book), var run = phones[phoneID]?.runs[book], run.access == .on, !run.paused else { return }
        if run.syncing {
            run.again = true
            phones[phoneID]?.runs[book] = run
            return
        }
        phones[phoneID]?.runs[book] = Run(access: run.access, syncing: true)
        sendSync(phoneID, book)
    }

    private func sendSync(_ phoneID: String, _ book: PhonebookBook) {
        let id = newRequestID()
        phones[phoneID]?.runs[book]?.pending = id
        guard send(phoneID, book.syncKind, PhonebookRequests.sync(requestID: id, since: cursor(phoneID, book))) else {
            stopped(phoneID, book, id)
            return
        }
        schedule(Self.requestTimeout) { [weak self] in self?.stopped(phoneID, book, id) }
    }

    /// The request got no answer: what arrived stays, and the next change or connection goes on from there.
    private func stopped(_ phoneID: String, _ book: PhonebookBook, _ id: String) {
        guard phones[phoneID]?.runs[book]?.pending == id else { return }
        phones[phoneID]?.runs[book]?.pending = nil
        phones[phoneID]?.runs[book]?.syncing = false
    }

    private func arrived(_ phoneID: String, _ book: PhonebookBook, requestID: String, cursor next: String?, more: Bool, reset: Bool,
                         error: String?, apply: () -> Void) {
        guard var run = phones[phoneID]?.runs[book], run.pending == requestID else { return }
        run.pending = nil
        if let error {
            run.syncing = false
            phones[phoneID]?.runs[book] = run
            if error == "rate_limited" { schedule(Self.rateWait) { [weak self] in self?.start(phoneID, book) } }
            return
        }
        if reset {
            clear(phoneID, book)
            // Twice in one run would never end.
            let goOn = !run.reset
            run.reset = true
            run.syncing = goOn
            phones[phoneID]?.runs[book] = run
            if goOn { sendSync(phoneID, book) }
        } else {
            let before = cursor(phoneID, book)
            apply()
            run.pages += 1
            if more, before != next, run.pages < Self.maximumPages {
                phones[phoneID]?.runs[book] = run
                sendSync(phoneID, book)
            } else {
                let again = run.again
                run.syncing = false
                run.again = false
                phones[phoneID]?.runs[book] = run
                if again { start(phoneID, book) }
                if book == .contacts { pumpPhotos(phoneID) }
            }
        }
        persist(phoneID, book)
        revision += 1
        if book == .contacts { onNamesChanged(phoneID) }
    }

    // MARK: Photos

    /// The next photos this Mac does not have; one request at a time, after the names.
    private func pumpPhotos(_ phoneID: String) {
        guard isAvailable(phoneID, .contacts) else { return }
        let order = ordered(phoneID)
        guard let phone = phones[phoneID], phone.photoRequest == nil, phone.runs[.contacts]?.paused != true else { return }
        let full = phone.photos.count >= PhonebookLimits.photos
        let wanted = order.lazy.filter { contact in
            guard let value = contact.photo, !phone.noPhoto.contains(contact.id) else { return false }
            let have = phone.photos[contact.id]
            return have?.photo != value && (!full || have != nil)
        }.prefix(PhonebookLimits.photosPerRequest).map(\.id)
        let ids = Array(wanted)
        guard !ids.isEmpty else {
            savePhotos(phoneID)
            return
        }
        let id = newRequestID()
        guard send(phoneID, PhonebookKinds.contactsPhotos, PhonebookRequests.photos(requestID: id, ids: ids)) else { return }
        phones[phoneID]?.photoRequest = (id, ids)
        schedule(Self.requestTimeout) { [weak self] in
            guard let self, self.phones[phoneID]?.photoRequest?.id == id else { return }
            // Not again in this session; the names matter more.
            self.phones[phoneID]?.photoRequest = nil
            self.phones[phoneID]?.noPhoto.formUnion(ids)
            self.pumpPhotos(phoneID)
        }
    }

    private func photosArrived(_ result: PhonebookPhotosResult, from phoneID: String) {
        guard let request = phones[phoneID]?.photoRequest, request.id == result.requestID else { return }
        phones[phoneID]?.photoRequest = nil
        if result.error == "rate_limited" {
            schedule(Self.rateWait) { [weak self] in self?.pumpPhotos(phoneID) }
            return
        }
        for id in request.contacts {
            let value = phones[phoneID]?.contacts.contacts[id]?.photo
            // Only what was asked for, for a contact still here.
            if let photo = result.photos[id], value != nil {
                phones[phoneID]?.photos[id] = photo
                phones[phoneID]?.unsavedPhotos += 1
            }
            // No photo there now, or a newer one than the last page said: it waits for the next change.
            if phones[phoneID]?.photos[id]?.photo != value { phones[phoneID]?.noPhoto.insert(id) }
        }
        if let unsaved = phones[phoneID]?.unsavedPhotos, unsaved >= Self.photosPerSave { savePhotos(phoneID) }
        revision += 1
        pumpPhotos(phoneID)
    }

    // MARK: Saving

    private func saveKey(_ phoneID: String, _ book: PhonebookBook) -> String { "\(book.rawValue)|\(phoneID)" }

    /// Writes the copy at most once a second.
    private func persist(_ phoneID: String, _ book: PhonebookBook) {
        guard saves.insert(saveKey(phoneID, book)).inserted else { return }
        schedule(1) { [weak self] in self?.save(phoneID, book) }
    }

    private func save(_ phoneID: String, _ book: PhonebookBook) {
        // Turned off meanwhile: nothing is written back.
        guard saves.remove(saveKey(phoneID, book)) != nil, isOn(phoneID, book), let phone = phones[phoneID] else { return }
        if book == .contacts { store.save(phone.contacts, for: phoneID) } else { store.save(phone.history, for: phoneID) }
    }

    private func savePhotos(_ phoneID: String) {
        guard isOn(phoneID, .contacts), let phone = phones[phoneID], phone.unsavedPhotos > 0 else { return }
        phones[phoneID]?.unsavedPhotos = 0
        store.save(photos: phone.photos, for: phoneID)
    }

    /// Saves now (a phone left, and tests).
    func flush() {
        for id in phones.keys {
            for book in PhonebookBook.allCases { save(id, book) }
            savePhotos(id)
        }
    }
}
