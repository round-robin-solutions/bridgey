import Foundation

// The Phone files window's search. It looks through what is loaded, by name and by the folder shown under it, and
// asks the phone for nothing.

enum PhoneFilesSearch {
    /// The entries that match every word of `query`, in their order; nil when nothing is typed.
    static func filter(_ entries: [PhoneFileEntry], query: String) -> [PhoneFileEntry]? {
        let words = query.split(whereSeparator: \.isWhitespace).map(String.init)
        guard !words.isEmpty else { return nil }
        return entries.filter { entry in
            words.allSatisfy { word in
                entry.name.localizedStandardContains(word) || entry.location?.localizedStandardContains(word) == true
            }
        }
    }
}
