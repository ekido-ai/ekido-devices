//! When copies of the same piece come back: which ones count.

use std::collections::HashSet;

/// Copies a piece may reach before we give up on it.
pub const MAX_COPIES: usize = 5;

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Wait,
    /// The copies don't agree. Ask one more phone.
    AskAnother,
    GiveUp,
    /// Which copies are accepted. The first accepted one is the answer.
    Accept(Vec<bool>),
}

fn plain(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Answers with fewer words than this must be the same.
const SHORT: usize = 4;
/// How much two long answers to the same row share, on average over a piece.
const ALIKE: f64 = 0.15;

/// The share of word pairs that two texts have in common, from 0 to 1.
fn shared(a: &str, b: &str) -> f64 {
    let pairs = |text: &str| -> HashSet<(String, String)> {
        let words: Vec<String> = text
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect();
        words
            .windows(2)
            .map(|w| (w[0].clone(), w[1].clone()))
            .collect()
    };
    let (a, b) = (pairs(a), pairs(b));
    let all = a.union(&b).count();
    if all == 0 {
        0.0
    } else {
        a.intersection(&b).count() as f64 / all as f64
    }
}

/// Two honest phones word a long answer differently, because their chips round differently: on one phone, its NPU and its CPU gave
/// the same text for only 6 of 128 product descriptions. But they shared 26 to 51% of the word pairs in every piece of 16 rows, and
/// answers that belong to other rows shared 5 to 8%. So long answers are compared by what they share, and short ones, like a label,
/// must be the same in half of the rows. Both limits come from one phone, one task and an untrained model: measure again with more
/// phones before any real money is paid. The answer to a very similar row still passes.
fn agree(a: &[String], b: &[String]) -> bool {
    let words = |text: &str| text.split_whitespace().count();
    let (mut short, mut same, mut long, mut alike) = (0, 0, 0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let equal = plain(x) == plain(y);
        if words(x).min(words(y)) < SHORT {
            short += 1;
            same += usize::from(equal);
        } else {
            long += 1;
            alike += if equal { 1.0 } else { shared(x, y) };
        }
    }
    a.len() == b.len() && same * 2 >= short && alike >= ALIKE * f64::from(long)
}

pub fn decide(copies: &[Vec<String>], wanted: usize) -> Decision {
    if copies.len() < wanted.max(1) {
        return Decision::Wait;
    }
    if wanted <= 1 {
        return Decision::Accept(vec![true; copies.len()]);
    }
    for (i, one) in copies.iter().enumerate() {
        if copies[i + 1..].iter().any(|other| agree(one, other)) {
            return Decision::Accept(copies.iter().map(|other| agree(one, other)).collect());
        }
    }
    if wanted < MAX_COPIES {
        Decision::AskAnother
    } else {
        Decision::GiveUp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|r| r.to_string()).collect()
    }

    #[test]
    fn a_single_copy_counts_when_only_one_was_asked_for() {
        assert_eq!(decide(&[], 1), Decision::Wait);
        assert_eq!(decide(&[copy(&["a"])], 1), Decision::Accept(vec![true]));
        assert_eq!(decide(&[copy(&["a"])], 2), Decision::Wait);
    }

    #[test]
    fn spaces_and_capitals_do_not_matter() {
        let (a, b) = (copy(&["A  red shirt\n"]), copy(&["a red shirt"]));
        assert_eq!(decide(&[a, b], 2), Decision::Accept(vec![true, true]));
    }

    #[test]
    fn a_third_phone_decides_and_the_odd_one_gets_nothing() {
        let (good, bad) = (copy(&["a", "b", "c"]), copy(&["x", "y", "z"]));
        assert_eq!(
            decide(&[bad.clone(), good.clone()], 2),
            Decision::AskAnother
        );
        assert_eq!(
            decide(&[bad, good.clone(), good], 3),
            Decision::Accept(vec![false, true, true])
        );
    }

    #[test]
    fn it_gives_up_when_nobody_agrees() {
        let copies: Vec<_> = (0..MAX_COPIES).map(|i| vec![i.to_string()]).collect();
        assert_eq!(decide(&copies, MAX_COPIES), Decision::GiveUp);
    }

    #[test]
    fn long_answers_may_be_worded_differently_but_not_made_up() {
        let cpu = copy(&["This cushion cover is made of high-quality cotton fabric, featuring a plain weave design."]);
        let npu = copy(&["The cushion cover is made of high-quality cotton fabric, which is soft and comfortable."]);
        let other = copy(&[
            "A water bottle in stainless steel that keeps drinks cold, with a loop to carry it.",
        ]);
        assert!(agree(&cpu, &npu));
        assert!(!agree(&cpu, &other));
        // A label or an empty answer can't hide behind the looser rule.
        assert!(!agree(&copy(&["positive"]), &copy(&["negative"])));
        assert!(!agree(&cpu, &copy(&[""])));
    }

    #[test]
    fn one_different_row_out_of_four_is_fine() {
        let (a, b) = (copy(&["a", "b", "c", "d"]), copy(&["a", "b", "c", "x"]));
        assert_eq!(decide(&[a, b], 2), Decision::Accept(vec![true, true]));
    }
}
