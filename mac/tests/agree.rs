//! Would the server pay for a Mac's answers? It compares them with another device's, by its own rule. `mac.yml` makes the Mac's answers.

#[path = "../../server/src/agree.rs"]
#[rustfmt::skip] // the server's own checks format it, by an older edition
mod agree;

use agree::{Decision, decide};

/// What a phone's and the Windows app's engine answered to `windows/engine/test/pieces.json` at GitHub on 30 December 2026, with the model that
/// `mac.yml` fetches. The phone's test writes a new line as " | ".
const OTHERS: [(&str, &str); 2] = [
    ("a phone", include_str!("phone-answers.json")),
    ("a Windows PC", include_str!("windows-answers.json")),
];

fn read(answers: &str) -> Vec<String> {
    let answers: serde_json::Value = serde_json::from_str(answers).unwrap();
    let answers = answers["answers"].as_array().unwrap();
    answers
        .iter()
        .map(|answer| answer["text"].as_str().unwrap().to_string())
        .collect()
}

fn both_are_paid(one: &[String], other: &[String]) -> bool {
    decide(&[one.to_vec(), other.to_vec()], 2) == Decision::Accept(vec![true, true])
}

/// EKIDO_ANSWERS=mac-answers.json cargo test --test agree -- --ignored
#[test]
#[ignore = "needs the answers of a Mac's engine"]
fn the_server_takes_a_macs_answers() {
    let file = std::env::var("EKIDO_ANSWERS").expect("EKIDO_ANSWERS is the file with them");
    let mac = read(&std::fs::read_to_string(file).unwrap());
    for (device, answers) in OTHERS {
        let mut other = read(answers);
        assert!(both_are_paid(&mac, &other), "{device} answered otherwise");
        // The rule has to notice answers to other rows, or this says nothing.
        other.rotate_left(1);
        assert!(!both_are_paid(&mac, &other), "{device}, one row off");
    }
}
