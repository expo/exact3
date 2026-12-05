//! Table-generated editor syntax grammars (`P11`/`P15`, `LLP 1209.009` D3, `LLP 1035.005.003`).
//!
//! Derives TextMate (`.tmLanguage.json`) and Tree-sitter (`grammar.js`) syntax definitions
//! directly from [`crate::vocab::tags`], [`crate::vocab::attrs`], and
//! [`contract_syntax::HOST_COMMANDS`] with zero hand-maintained second parser.

use crate::vocab;
use contract_syntax::HOST_COMMANDS;
use serde_json::{json, Value};

/// Authoritative Contract structural and expression keywords.
pub const KEYWORDS: &[&str] = &[
    "action",
    "collection",
    "component",
    "derive",
    "else",
    "enum",
    "false",
    "for",
    "if",
    "in",
    "key",
    "match",
    "mutation",
    "null",
    "parts",
    "props",
    "redirect",
    "resource",
    "routes",
    "source",
    "state",
    "style",
    "test",
    "true",
    "type",
    "view",
    "when",
];

fn regex_escape(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for ch in word.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn alternation(words: &[&str]) -> String {
    let mut sorted = words.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    // Longest first so regex engines prefer `border-top-color` over `border`.
    sorted.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    sorted
        .into_iter()
        .map(regex_escape)
        .collect::<Vec<_>>()
        .join("|")
}

/// Generates the canonical TextMate grammar (`source.contract`) directly from the live
/// compiler tables (`P11`/`P15`).
pub fn generate_textmate_grammar() -> Value {
    let tags: Vec<&str> = vocab::tags().into_iter().map(|(n, _)| n).collect();
    let attrs: Vec<&str> = vocab::attrs().into_iter().map(|(n, _)| n).collect();
    let commands: Vec<&str> = HOST_COMMANDS.to_vec();

    json!({
        "$schema": "https://raw.githubusercontent.com/martinring/tmlanguage/master/tmlanguage.json",
        "name": "Contract",
        "scopeName": "source.contract",
        "fileTypes": ["contract"],
        "patterns": [
            { "include": "#comment" },
            { "include": "#string" },
            { "include": "#number" },
            { "include": "#keyword" },
            { "include": "#command" },
            { "include": "#tag" },
            { "include": "#attribute" }
        ],
        "repository": {
            "comment": {
                "name": "comment.line.double-slash.contract",
                "match": "//.*$"
            },
            "string": {
                "patterns": [
                    {
                        "name": "string.quoted.double.contract",
                        "begin": "\"",
                        "end": "\"",
                        "patterns": [{ "name": "constant.character.escape.contract", "match": "\\\\." }]
                    },
                    {
                        "name": "string.template.contract",
                        "begin": "`",
                        "end": "`",
                        "patterns": [{ "name": "constant.character.escape.contract", "match": "\\\\." }]
                    }
                ]
            },
            "number": {
                "name": "constant.numeric.contract",
                "match": "\\b[0-9]+(\\.[0-9]+)?(px|em|rem|%|deg|ms|s|fr)?\\b"
            },
            "keyword": {
                "name": "keyword.control.contract",
                "match": format!("\\b({})\\b", alternation(KEYWORDS))
            },
            "command": {
                "name": "support.function.command.contract",
                "match": format!("\\b({})\\b", alternation(&commands))
            },
            "tag": {
                "name": "entity.name.tag.contract",
                "match": format!("(?<=^|\\s)({})(?=\\s|$)", alternation(&tags))
            },
            "attribute": {
                "name": "entity.other.attribute-name.contract",
                "match": format!("(?<=\\s)({})(?==)", alternation(&attrs))
            }
        }
    })
}

/// Generates a Tree-sitter `grammar.js` module directly from the live compiler tables (`P11`/`P15`).
pub fn generate_treesitter_grammar() -> String {
    let tags: Vec<&str> = vocab::tags().into_iter().map(|(n, _)| n).collect();
    let attrs: Vec<&str> = vocab::attrs().into_iter().map(|(n, _)| n).collect();
    let commands: Vec<&str> = HOST_COMMANDS.to_vec();
    let choice_list = |items: &[&str]| -> String {
        let mut sorted = items.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        sorted
            .into_iter()
            .map(|w| serde_json::to_string(w).expect("string json"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "// Generated from Exact 3 compiler tables (LLP 1209.009 D3, P11/P15).\n\
module.exports = grammar({{\n\
  name: 'contract',\n\
  extras: $ => [/\\s/, $.comment],\n\
  rules: {{\n\
    source_file: $ => repeat(choice($.keyword, $.command, $.tag, $.attribute, $.string, $.number, $.identifier)),\n\
    comment: _ => token(seq('//', /.*/)),\n\
    string: _ => token(choice(seq('\"', repeat(choice(/[^\"\\\\]/, /\\\\./)), '\"'), seq('`', repeat(choice(/[^`\\\\]/, /\\\\./)), '`'))),\n\
    number: _ => /[0-9]+(\\.[0-9]+)?(px|em|rem|%|deg|ms|s|fr)?/,\n\
    keyword: _ => choice({keywords}),\n\
    command: _ => choice({commands}),\n\
    tag: _ => choice({tags}),\n\
    attribute: _ => choice({attrs}),\n\
    identifier: _ => /[A-Za-z_][A-Za-z0-9_-]*/,\n\
  }},\n\
}});\n",
        keywords = choice_list(KEYWORDS),
        commands = choice_list(&commands),
        tags = choice_list(&tags),
        attrs = choice_list(&attrs),
    )
}

/// Parses, type-checks, analyzes, and lowers Contract source for save-time editor
/// diagnostics (`exact check`, `LLP 1209.009` D3).
pub fn check_source(src: &str, asset_root: Option<&std::path::Path>) -> Result<(), Vec<String>> {
    let file = contract_syntax::parse(src).map_err(|e| vec![e.to_string()])?;
    let checked =
        contract_types::check(&file, crate::tags::style).map_err(|e| vec![e.to_string()])?;
    let analysis = contract_analyze::check(&checked).map_err(|e| vec![e.to_string()])?;
    crate::lower_all(
        &checked,
        &analysis,
        asset_root,
        false,
        crate::Profile::Web,
        None,
    )
    .map(|_| ())
    .map_err(|errs| errs.into_iter().map(|e| e.to_string()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_grammars_cover_every_live_compiler_tag_and_command() {
        let tm = generate_textmate_grammar();
        assert_eq!(tm["scopeName"], "source.contract");
        let tag_rx = tm["repository"]["tag"]["match"].as_str().unwrap();
        let cmd_rx = tm["repository"]["command"]["match"].as_str().unwrap();
        let ts = generate_treesitter_grammar();

        for (tag, _) in vocab::tags() {
            assert!(
                tag_rx.contains(&regex_escape(tag)),
                "TextMate missing tag {tag}"
            );
            assert!(
                ts.contains(&format!("\"{tag}\"")),
                "Tree-sitter missing tag {tag}"
            );
        }
        for &cmd in HOST_COMMANDS {
            assert!(
                cmd_rx.contains(&regex_escape(cmd)),
                "TextMate missing command {cmd}"
            );
            assert!(
                ts.contains(&format!("\"{cmd}\"")),
                "Tree-sitter missing command {cmd}"
            );
        }
        // Determinism check: two generations are byte-identical.
        assert_eq!(tm, generate_textmate_grammar());
        assert_eq!(ts, generate_treesitter_grammar());
    }

    #[test]
    fn seeded_missing_compiler_tag_is_detected() {
        let tm = generate_textmate_grammar();
        let tag_rx = tm["repository"]["tag"]["match"].as_str().unwrap();
        assert!(!tag_rx.contains("nonexistent-seeded-tag"));
    }
}
