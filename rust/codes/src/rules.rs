//! The cheap reader that needs no model: it answers only when the words around one number leave no doubt, and
//! says nothing otherwise, so a message it is unsure about goes on to the model (docs/mesh-and-codes.md, "The phone
//! as a reader").
//!
//! It is certain when all of this holds:
//!
//! - every letter is Latin or Cyrillic, and no word is romanised Hindi or Urdu: the words that say "expired" or
//!   "used" are only known here in English and Russian (and by stem in a few more languages);
//! - no word says the code is old, used, wrong, a promotion, a delivery or a place's door code, once the usual safety
//!   sentences ("do not share", "expires in 10 minutes") are set aside;
//! - exactly one number is named as the code by a fixed phrase ("OTP is 482913", "482913 is your Acme code",
//!   "Use 482913 to verify", "Код: 482913"), followed by the end of the sentence or a known word;
//! - no other bare number of four to eight digits is left, once amounts, dates, phone numbers and numbers that are
//!   labelled (card, account, reference) are set aside;
//! - the number is not a year, and the [guard](crate::guard) finds it in the message.
//!
//! Only digits: a code with letters ("X7KP92") looks like a promo code, so the model decides. A pattern that fails at
//! run time counts as doubt.

use crate::guard;
use crate::text::code_guard_text;
use crate::utf16::regex;
use fancy_regex::Regex;
use std::sync::OnceLock;

const L: &str = "(?<![0-9A-Za-z])";
const R: &str = "(?![0-9A-Za-z])";
const CYRILLIC_L: &str = r"(?<![\x{0400}-\x{04FF}])";
const CYRILLIC_R: &str = r"(?![\x{0400}-\x{04FF}])";

/// What may not touch a code: before it, a letter, a digit or the inside of an amount, a date or a phone number.
const BEFORE: &str = r"(?<![0-9A-Za-z.,:/+*#₹$€£-])";
const AFTER: &str = r"(?![0-9A-Za-z]|[.,:/-][0-9]| ?%)";
const DIGITS: &str = "(?:[0-9]{4,8}|[0-9]{3}[ -][0-9]{3})";

const WORD: &str = "(?:otp|one[ -]?time (?:password|passcode|pin|code)|(?:verification|security|login|log-?in|sign-?in|authentication|confirmation) (?:code|pin|otp)|passcode|code)";
const WORD_RU: &str = "(?:код(?: подтверждения| для входа| доступа)?|одноразовый (?:код|пароль)|пароль)";

macro_rules! pattern {
    ($name:ident, $build:expr) => {
        fn $name() -> &'static Regex {
            static CELL: OnceLock<Regex> = OnceLock::new();
            CELL.get_or_init(|| regex(&$build))
        }
    };
}

/// The phrases that name a number as the code. Group `c` is the number, with a prefix such as "G-".
fn phrases() -> &'static [Regex] {
    static CELL: OnceLock<Vec<Regex>> = OnceLock::new();
    CELL.get_or_init(|| {
        let code = format!("(?P<c>{BEFORE}(?:[A-Za-z]{{1,2}}-)?{DIGITS}){AFTER}");
        [
            // "OTP is 482913", "Your verification code: 482 913", "OTP (one time) is: 482913"
            format!(r"(?i){L}{WORD}(?: \([a-z -]{{2,20}}\))?(?: is|:| is:| -|=)? ?:? ?{code}"),
            // "OTP for net banking login is 482913"
            format!(r"(?i){L}{WORD}(?: (?:for|to|on|from)(?: [\w.,&'*/()-]+){{1,10}}?)(?: is|:| is:) ?{code}"),
            // "482913 is your Acme verification code"
            format!(r"(?i){code} is (?:the |your |ur )(?:[\w.&'()-]+ ){{0,5}}?{WORD}{R}"),
            // "Use 482913 as your login code"
            format!(r"(?i){code} (?:is|as) (?:the |your )?(?:[\w.&'()-]+ ){{0,3}}?{WORD}{R}"),
            // "Use 482913 to verify your number"
            format!("(?i){L}(?:use|enter) {code} to (?:verify|confirm|log ?in|sign ?in|authori[sz]e|approve|complete|continue|finish|link|reset|register){R}"),
            // "Ваш код подтверждения: 482913"
            format!("(?i){CYRILLIC_L}{WORD_RU}(?: ?[:\\-—–]| —)? ?{code}"),
            // "482913 — ваш код"
            format!("(?i){code} ?[-—–] ?(?:это )?(?:ваш )?{WORD_RU}{CYRILLIC_R}"),
        ]
        .iter()
        .map(|p| regex(p))
        .collect()
    })
}

// What may follow the number: the end of the sentence, or a word that leaves the number the code. "OTP 482913 has
// expired" and "OTP 482913 ka time khatam" stop here.
pattern!(followed_by, format!(
    r"(?i)^\s*(?:$|[.,;!)\]\n|]|[-–—] |(?:is|as|to|for|and|on|at|in|into|with|will|valid|within|when|before|expires|your|from|by|или|для|и|на|в|действ\w*|никому|это|–|-)(?![A-Za-z\x{{0400}}-\x{{04FF}}]))"
));

// Safety sentences and lifetimes, set aside before the refusal words are looked for ("If this was not you, ...").
pattern!(set_aside,
    r"(?i)(?:do not|don't|never|not to|dont)\s+(?:ever )?(?:share|disclose|tell|give|forward|reply|respond)[^.!\n]*|if (?:you|this) (?:did|was|were|have|do)(?:n't| not| n’t)[^.!\n]*|not (?:you|requested|done by you)[^.!\n]*|will never (?:ask|call)[^.!\n]*|valid (?:only )?(?:for|till|until)[^.!\n]*|expires? (?:in|at|after|on)[^.!\n]*|expiring in[^.!\n]*|never[ -]?share[^.!\n]*|не (?:сообщайте|говорите|показывайте|передавайте)[^.!\n]*|если (?:вы|это) не[^.!\n]*".to_string()
);

pattern!(refusal, format!(
    r"(?i){L}(?:expired?|expiry|no longer|already|used|not valid|invalid|incorrect|wrong|failed|fail|cancell?ed|old|older|earlier|previous(?:ly)?|last|new (?:code|otp|one|pin|password|passcode)|latest|replaced?|replaces|instead|superseded|void|ignore (?:this |the )?(?:code|otp|pin)|promo|coupon|voucher|discount|offer|off|referral|refer|gift|cashback|redeem|win|zip|postal|pin ?code|area|error|tracking|awb|booking|pnr|meeting|webinar|gate|door|wifi|wi-fi|locker|deliver(?:y|ed)|parcel|package|courier|rider|driver|ride|trip|agent|visitor|guest|entry|not|isn't|wasn't|don't use|cannot|won't|sample|example|dummy|test|demo|mock){R}|{CYRILLIC_L}(?:не действ|недейств|истёк|истек|использован|стар|промокод|купон|скидк|курьер|посылк|ошиб|неверн|отмен)"
));

// The same in languages this reader does not otherwise know, by stem.
pattern!(refusal_stem, "(?i)expir|caduc|vencid|abgelauf|ungültig|scadut|verlopen|périm|utilis|usado|usad|usato|gebruikt|benutzt|verwendet".to_string());

// Romanised Hindi and Urdu: its refusal words are not known here.
pattern!(romanised, format!(
    r"(?i)(?<![A-Za-z])(?:hai|hain|ka|ki|ke|ko|kar|karo|karein|karen|kiya|ho|hua|gaya|gayi|nahi|nahin|na|ab|aap|aapka|aapki|apna|se|mein|yeh|ye|bhai|liye|wala|khatam|pehle|kisi|mat|purana|purani|naya|nayi|galat)(?![A-Za-z])"
));

// "Order code", "Country code": codes that sign nobody in.
pattern!(other_kind, format!(
    "(?i){L}(?:ifsc|swift|country|dial|dialling|qr|source|tax|order|product|company|dress|student|class|customer|room|branch|vendor|item|style|colour|color|invite|invitation|activation|course|postcode|bar)[ -](?:pass)?codes?{R}"
));

// The message is about signing in or approving something, so a bare "code" is a one-time code.
pattern!(sign_in, format!(
    r"(?i){L}(?:otp|passcode|one[ -]?time|verification|verify|verifying|security|log ?in|log-in|sign ?in|sign-in|authentication|authenticate|authori[sz]e|confirm|confirmation|expires?|expiring|valid|(?:not|never|don't) share){R}|{CYRILLIC_L}(?:подтвержд|вход|войти|никому|одноразов|парол|действ)"
));
pattern!(code_word, format!("(?i){L}(?:otp|passcode|code|one[ -]?time){R}|код|парол"));

// Numbers that say what they are: amounts, cards, references, phone numbers, times and dates.
pattern!(labelled, format!(
    r"(?i)(?:{L}(?:rs|inr|usd|eur|gbp)\.? ?|[₹$€£] ?)[0-9][0-9,. ]*|{L}(?:ending(?: in| with)?|a/c|acct?|account|card|ref(?:erence)?|call|helpline|mobile|phone|number|order|txn|sms|dial)(?: (?:no|number|id|on|at))?[ .:#*xX+-]*[0-9][0-9 -]*[0-9]|{L}[0-9]{{3,4}} ?hrs{R}|{L}[0-9]{{1,2}} ?[A-Za-z]{{3,9}},? ?[0-9]{{4}}{R}|{L}[A-Za-z]{{3,9}} [0-9]{{1,2}}, [0-9]{{4}}{R}|[xX*]+[0-9]{{3,6}}|\+[0-9][0-9 -]{{7,16}}|{L}1[89]00 [0-9][0-9 ]{{5,9}}"
));
pattern!(bare_number, format!("{BEFORE}{DIGITS}{AFTER}"));
pattern!(year, "^(?:19|20)[0-9]{2}$".to_string());
pattern!(prefix, "^[A-Za-z]{1,2}-".to_string());

/// True when the pattern matches, and when it cannot tell (it gave up): a refusal must never be missed.
fn refuses(pattern: &Regex, text: &str) -> bool {
    pattern.is_match(text).unwrap_or(true)
}

/// True only when the pattern certainly matches.
fn says(pattern: &Regex, text: &str) -> bool {
    pattern.is_match(text).unwrap_or(false)
}

/// Every match replaced by a space, or `None` when the pattern gave up.
fn without(pattern: &Regex, text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for found in pattern.find_iter(text) {
        let found = found.ok()?;
        out.push_str(&text[last..found.start()]);
        out.push(' ');
        last = found.end();
    }
    out.push_str(&text[last..]);
    Some(out)
}

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// Letters outside Latin and Cyrillic.
fn unknown_script(text: &str) -> bool {
    text.chars().any(|c| c.is_alphabetic() && !matches!(c as u32, 0..=0x24F | 0x400..=0x4FF))
}

/// The code in `text` (joined, `code_read_text`) when the rules leave no doubt, as the guard writes it. `None` means
/// "not sure", never "no code".
pub fn certain(text: &str) -> Option<String> {
    let guarded = code_guard_text(text);
    let scan = guarded.as_str();
    if unknown_script(scan) || refuses(romanised(), scan) || refuses(other_kind(), scan) {
        return None;
    }
    let plain = without(set_aside(), scan)?;
    if refuses(refusal(), &plain) || refuses(refusal_stem(), &plain) {
        return None;
    }
    if !says(sign_in(), scan) || !says(code_word(), scan) {
        return None;
    }
    let mut code: Option<String> = None;
    for phrase in phrases() {
        for captures in phrase.captures_iter(scan) {
            let named = captures.ok()?.name("c")?;
            if !says(followed_by(), &scan[named.end()..]) {
                continue;
            }
            let value = digits(&prefix().replace(named.as_str(), ""));
            if code.as_ref().is_some_and(|known| *known != value) {
                return None;
            }
            code = Some(value);
        }
    }
    let code = code?;
    if refuses(year(), &code) {
        return None;
    }
    let unexplained = without(labelled(), scan)?;
    for number in bare_number().find_iter(unexplained.as_str()) {
        if digits(number.ok()?.as_str()) != code {
            return None;
        }
    }
    guard::accept(Some(&code), scan)
}
