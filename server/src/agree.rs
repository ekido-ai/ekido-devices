//! When copies of the same piece come back: which ones count.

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

/// Two honest phones can word a row differently, because their chips round differently. Someone who made the answers up matches
/// almost nothing. Half of the rows is a first guess: set it from real phones before any real money is paid.
fn agree(a: &[String], b: &[String]) -> bool {
    let same = a
        .iter()
        .zip(b)
        .filter(|(x, y)| plain(x) == plain(y))
        .count();
    a.len() == b.len() && same * 2 >= a.len()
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
    fn one_different_row_out_of_four_is_fine() {
        let (a, b) = (copy(&["a", "b", "c", "d"]), copy(&["a", "b", "c", "x"]));
        assert_eq!(decide(&[a, b], 2), Decision::Accept(vec![true, true]));
    }
}
