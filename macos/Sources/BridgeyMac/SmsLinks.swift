import Foundation

/// A web or email address, or a phone number, written in a text message.
struct SmsLink: Equatable {
    enum Kind: Equatable {
        case web(URL)
        case number(String)
    }

    /// In the message's text, in UTF-16 units.
    let range: NSRange
    let kind: Kind

    /// What the bubble's text carries. A number is `tel:`, which the Messages window answers with a menu and never
    /// passes on, so a click cannot start a call.
    var url: URL? {
        switch kind {
        case let .web(url): url
        case let .number(number): URL(string: "tel:\(number)")
        }
    }
}

/// Finds addresses and numbers in message text on this Mac, by reading the text only: nothing is looked up, fetched
/// or previewed, and an address opens only when it is clicked.
enum SmsLinks {
    /// Shorter runs of digits are codes, amounts and short codes far more often than numbers to call.
    static let minimumDigits = 7

    private final class Found {
        let links: [SmsLink]
        init(_ links: [SmsLink]) { self.links = links }
    }

    private static let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType([.link, .phoneNumber]).rawValue)
    /// The window draws often and texts do not change, so each is read once. In memory only.
    private static let cache: NSCache<NSString, Found> = {
        let cache = NSCache<NSString, Found>()
        cache.countLimit = 500
        return cache
    }()

    /// `truncated`: the phone cut the text, so an address running to its end is incomplete and stays plain.
    static func find(in text: String, truncated: Bool = false) -> [SmsLink] {
        let key = (truncated ? "1" : "0") + text
        if let known = cache.object(forKey: key as NSString) { return known.links }
        let links = read(text, truncated: truncated)
        cache.setObject(Found(links), forKey: key as NSString)
        return links
    }

    /// Text messages turned off, or a phone forgotten: the texts read here go too.
    static func forgetAll() { cache.removeAllObjects() }

    private static func read(_ text: String, truncated: Bool) -> [SmsLink] {
        let whole = NSRange(text.startIndex..., in: text)
        guard whole.length > 0, let detector else { return [] }
        return detector.matches(in: text, range: whole).compactMap { match -> SmsLink? in
            if truncated, NSMaxRange(match.range) == whole.length { return nil }
            if match.resultType == .phoneNumber { return number(match.phoneNumber, at: match.range) }
            guard match.resultType == .link, let url = match.url else { return nil }
            switch url.scheme?.lowercased() {
            case "http", "https": return url.host?.isEmpty == false ? SmsLink(range: match.range, kind: .web(url)) : nil
            case "mailto": return SmsLink(range: match.range, kind: .web(url))
            case "tel": return number(String(url.absoluteString.dropFirst(4)), at: match.range)
            // Any other scheme could make another app act: it stays text.
            default: return nil
            }
        }
    }

    private static func number(_ raw: String?, at range: NSRange) -> SmsLink? {
        guard let raw, let number = normalizedPhoneNumber(raw), number.filter(\.isNumber).count >= minimumDigits else { return nil }
        return SmsLink(range: range, kind: .number(number))
    }

    /// The addresses in a message, each once, in order.
    static func addresses(_ links: [SmsLink]) -> [URL] {
        var seen = Set<URL>()
        return links.compactMap { link -> URL? in
            guard case let .web(url) = link.kind, seen.insert(url).inserted else { return nil }
            return url
        }
    }

    static func numbers(_ links: [SmsLink]) -> [String] {
        var seen = Set<String>()
        return links.compactMap { link -> String? in
            guard case let .number(number) = link.kind, seen.insert(number).inserted else { return nil }
            return number
        }
    }

    /// What Copy Link puts on the clipboard, and how a menu names one address among several.
    static func written(_ url: URL) -> String {
        guard url.scheme?.lowercased() == "mailto" else { return url.absoluteString }
        return String(url.absoluteString.dropFirst("mailto:".count))
    }

    static func menuTitle(_ url: URL) -> String {
        let text = written(url)
        return text.count > 48 ? String(text.prefix(47)) + "\u{2026}" : text
    }
}
