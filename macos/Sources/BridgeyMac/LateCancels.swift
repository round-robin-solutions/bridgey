import Foundation

/// A file or folder cancelled here while the other device was away. `id` is its transfer ID there.
struct LateCancel: Codable, Equatable {
    let peer: String
    let folder: Bool
    let id: String
    let at: Date
}

/// Cancels the other device has not heard yet: it is told once when it is back, so the part of a file it kept goes at once
/// instead of after its 24 hours. An owner-only file, so a restart does not lose them. IDs only, no names. Main thread only.
final class LateCancels {
    static let fileName = "late-cancels.json"
    static let maximum = 200

    private(set) var list: [LateCancel]
    private let fileURL: URL?
    private let clock: () -> Date

    /// `fileURL` nil keeps the list in memory only (tests).
    init(fileURL: URL? = LateCancels.defaultFileURL(), clock: @escaping () -> Date = Date.init) {
        self.fileURL = fileURL
        self.clock = clock
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .millisecondsSince1970
        let stored = fileURL.flatMap { try? Data(contentsOf: $0) }.flatMap { try? decoder.decode([LenientElement<LateCancel>].self, from: $0) } ?? []
        list = stored.compactMap(\.value).filter { FolderJSON.isWireID($0.id) }
    }

    func add(peer: String, folder: Bool, id: String) {
        change((list.filter { $0.id != id } + [LateCancel(peer: peer, folder: folder, id: id, at: clock())]).suffix(Self.maximum))
    }

    /// What `peer` has not heard yet; it leaves the list.
    func take(_ peer: String) -> [LateCancel] {
        let now = clock()
        let fresh = list.filter { now.timeIntervalSince($0.at) >= 0 && now.timeIntervalSince($0.at) < FolderTimeouts.resumeWindow }
        change(fresh.filter { $0.peer != peer })
        return fresh.filter { $0.peer == peer }
    }

    func forget(_ peer: String) { change(list.filter { $0.peer != peer }) }

    private func change(_ next: [LateCancel]) {
        guard next != list else { return }
        list = next
        guard let fileURL else { return }
        guard !next.isEmpty else {
            try? FileManager.default.removeItem(at: fileURL)
            return
        }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .millisecondsSince1970
        if let data = try? encoder.encode(next) { TrayStore.writeOwnerOnly(data, to: fileURL) }
    }

    static func defaultFileURL() -> URL {
        TrayStore.defaultDirectory().deletingLastPathComponent().appendingPathComponent(fileName)
    }
}
