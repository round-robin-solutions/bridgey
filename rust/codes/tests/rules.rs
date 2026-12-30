//! The rules reader: certain, or silent. A wrong code here would skip the model, so most cases are ones it must leave.

use bridgey_codes::rules::certain;
use bridgey_codes::text::code_read_text;
use serde_json::Value;
use std::path::PathBuf;

fn read(text: &str) -> Option<String> {
    certain(&code_read_text(text))
}

#[test]
fn plain_wording_is_certain() {
    for (text, code) in [
        ("OTP is 482913 for txn of INR 2,499.00 at AMAZON PAY on HDFC Bank card ending 4417. Valid till 14:32. Do not share OTP for security reasons.", "482913"),
        ("G-482917 is your Google verification code.", "482917"),
        ("Your code is 482 913. Do not share.", "482913"),
        ("Your verification code is 4 8 2 9 1 3", "482913"),
        ("Use 135260 to authorise IMPS of Rs.6,074.50 to a/c XXXX1124. Do not disclose this OTP to anyone.", "135260"),
        ("Ваш код подтверждения: 482913. Никому не сообщайте его.", "482913"),
        ("482913 — ваш код для входа", "482913"),
    ] {
        assert_eq!(read(text).as_deref(), Some(code), "{text}");
    }
}

#[test]
fn any_doubt_is_left_to_the_model() {
    for text in [
        "Your OTP 482913 has expired. Please request a new OTP to continue.",
        "Your Spotify code is 609711. Your earlier code 650528 has expired.",
        "Your code is 482913 and your PIN is 5512",
        "Your verification code is 482913. Visitor 771204 is waiting.",
        "Use code 482913 for 20% off. Valid today.",
        "Your verification code is X7KP92",
        "Order code: 482913. Valid for 5 minutes.",
        "Your booking code is 482913",
        "OTP 774012 ka time khatam. Resend karo.",
        "OTP 6672 का पहले ही उपयोग हो चुका है।",
        "Votre code 482913 a expiré",
        "Код 482913 больше не действует",
        "Your code is 2026. Do not share.",
        "Verify at https://example.com/verify/482913",
        "Lunch at 1300, platform 4821",
    ] {
        assert_eq!(read(text), None, "{text}");
    }
}

/// The benchmark messages: whatever the rules answer is the labelled code, and a message without one gets none.
#[test]
fn the_benchmark_has_no_wrong_answer() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../protocol/test-vectors/otp-samples.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut answered = 0;
    for sample in doc["samples"].as_array().unwrap() {
        let Some(code) = read(sample["body"].as_str().unwrap()) else { continue };
        answered += 1;
        let labels: Vec<String> =
            sample["code"].as_array().unwrap().iter().filter_map(Value::as_str).map(|c| c.chars().filter(char::is_ascii_digit).collect()).collect();
        assert!(labels.contains(&code), "{}: {code}", sample["id"]);
    }
    assert!(answered >= 8, "only {answered} answered");
}

#[test]
fn ffi_rules_say_found_unsure_or_skip() {
    let call = |request: Value| -> Value { serde_json::from_str(&bridgey_codes::ffi::call(&request.to_string())).unwrap() };
    let sms = call(serde_json::json!({"op": "rules", "channel": "sms", "text": "OTP is 482913. Do not share."}));
    assert_eq!((&sms["outcome"], &sms["code"]), (&Value::from("found"), &Value::from("482913")));
    let unsure = call(serde_json::json!({"op": "rules", "channel": "sms", "text": "Heads up! 927403 links your TV."}));
    assert_eq!((&unsure["outcome"], &unsure["code"]), (&Value::from("unsure"), &Value::Null));
    let promo = call(serde_json::json!({"op": "rules", "channel": "email", "text": "Use code FEST50 for 20% off. Unsubscribe"}));
    assert_eq!(promo["outcome"], "skip");
}
