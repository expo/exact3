//! Confirmation dialog shape and wording rules (LLP 1115 D6).
//!
//! Shared across lowering, painted hosts, native hosts, and `CoreEngine`.

use alloc::string::{String, ToString};

/// The alert shape: explanatory text, one cancel, and at most three buttons
/// with it. `texts` counts a prompt's text fields with its lines.
pub fn is_alert(texts: usize, actions: usize, cancels: usize) -> bool {
    texts > 0 && cancels == 1 && actions + cancels <= 3
}

/// An alert's words: its title is the label (`aria-label`, "Remove Book?"),
/// else its first line; its message is the rest, a line each.
pub fn alert_text(label: Option<&str>, lines: &[String]) -> (Option<String>, Option<String>) {
    let mut rest = lines;
    let title = match label.filter(|l| !l.is_empty()) {
        Some(label) => Some(label.to_string()),
        None => rest.split_first().map(|(first, others)| {
            rest = others;
            first.clone()
        }),
    };
    (title, (!rest.is_empty()).then(|| rest.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn an_alert_is_text_one_cancel_and_at_most_three_buttons() {
        assert!(is_alert(1, 1, 1), "Remove? Remove / Cancel");
        assert!(is_alert(2, 2, 1), "Save? Save / Discard / Cancel");
        assert!(!is_alert(0, 1, 1), "no text: a chooser");
        assert!(!is_alert(1, 1, 0), "no cancel");
        assert!(!is_alert(1, 1, 2), "two cancels");
        assert!(!is_alert(1, 3, 1), "four buttons: a chooser");
        assert!(is_alert(1, 0, 1), "text and a cancel alone");
    }

    #[test]
    fn an_alerts_title_is_its_label_else_its_first_line() {
        let lines = vec!["This cannot be undone.".to_string(), "Really.".to_string()];
        assert_eq!(
            alert_text(Some("Delete it?"), &lines),
            (
                Some("Delete it?".into()),
                Some("This cannot be undone.\nReally.".into())
            )
        );
        assert_eq!(
            alert_text(None, &lines),
            (
                Some("This cannot be undone.".into()),
                Some("Really.".into())
            )
        );
        assert_eq!(
            alert_text(Some(""), &lines[..1]),
            (Some("This cannot be undone.".into()), None)
        );
        assert_eq!(alert_text(None, &[]), (None, None));
    }
}
