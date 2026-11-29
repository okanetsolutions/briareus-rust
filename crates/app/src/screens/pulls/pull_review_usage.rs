//! Port of app/screen_pulls_pull_review_usage.c: a review's token and cost amounts in words.

use crate::theme::{format_cost, format_tokens};
use briareus_core::code_reviews::CodeReviewAmount;

/// An amount as the usage cells show it: "Unknown" without a known value, tokens or dollars (under a cent as "<$0.01",
/// "estimated" when the server estimated it), then what is partial and the turns without a price, each on a line
/// (C `screen_pulls_review_amount`).
pub(crate) fn review_amount(amount: &CodeReviewAmount, money: bool, estimated: bool, unpriced: usize) -> String {
    let known = amount.known > 0;
    let mut text = if !known {
        "Unknown".to_string()
    } else if !money {
        format_tokens(amount.value)
    } else if amount.value > 0.0 && amount.value < 0.01 {
        "<$0.01".to_string()
    } else {
        format_cost(amount.value)
    };
    if money && known && estimated {
        text.push_str(" estimated");
    }
    if known && amount.unknown > 0 {
        text.push_str(&format!("\npartial \u{b7} {} unknown", amount.unknown));
    }
    if unpriced > 0 {
        let join = if known && amount.unknown > 0 {
            " \u{b7} "
        } else if known {
            "\npartial \u{b7} "
        } else {
            "\n"
        };
        text.push_str(&format!("{join}{unpriced} unpriced turns"));
    }
    text
}
