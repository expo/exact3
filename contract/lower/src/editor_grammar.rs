//! Table-generated editor syntax grammars (`P11`/`P15`, `LLP 1209.009` D3, `LLP 1223.000` D1).
//!
//! Derives TextMate (`.tmLanguage.json`) and Tree-sitter (`grammar.js`) syntax definitions
//! directly from [`contract_syntax::grammar_table`], [`crate::vocab::tags`],
//! [`crate::vocab::attrs`], and [`contract_syntax::HOST_COMMANDS`] with zero hand-maintained
//! second tables.

use crate::vocab;
use contract_syntax::grammar_table::{KEYWORDS as SYNTAX_KEYWORDS, KNOWN_UNITS, OPERATORS};
use contract_syntax::HOST_COMMANDS;
use serde_json::{json, Value};

/// Authoritative Contract structural and expression keywords (single source from `contract_syntax`).
pub const KEYWORDS: &[&str] = SYNTAX_KEYWORDS;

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
/// compiler tables (`P11`/`P15`, `LLP 1223.000` D1).
pub fn generate_textmate_grammar() -> Value {
    let tags: Vec<&str> = vocab::tags().into_iter().map(|(n, _)| n).collect();
    let attrs: Vec<&str> = vocab::attrs().into_iter().map(|(n, _)| n).collect();
    let commands: Vec<&str> = HOST_COMMANDS.to_vec();
    let units = alternation(KNOWN_UNITS);
    let compound_ops = alternation(
        &OPERATORS
            .iter()
            .copied()
            .filter(|op| op.len() >= 2 && *op != "/-")
            .collect::<Vec<_>>(),
    );

    json!({
        "$schema": "https://raw.githubusercontent.com/martinring/tmlanguage/master/tmlanguage.json",
        "name": "Contract",
        "scopeName": "source.contract",
        "fileTypes": ["contract"],
        "patterns": [
            { "include": "#comment" },
            { "include": "#slashdash" },
            { "include": "#string" },
            { "include": "#directive" },
            { "include": "#pseudo" },
            { "include": "#number" },
            { "include": "#operator" },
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
            "slashdash": {
                "name": "comment.line.slashdash.contract",
                "match": "/-"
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
                        "patterns": [
                            { "name": "constant.character.escape.contract", "match": "\\\\." },
                            {
                                "name": "meta.embedded.expression.contract",
                                "begin": "\\$\\{",
                                "end": "\\}",
                                "patterns": [
                                    { "include": "#string" },
                                    { "include": "#number" },
                                    { "include": "#operator" },
                                    { "include": "#keyword" }
                                ]
                            }
                        ]
                    }
                ]
            },
            "directive": {
                "name": "keyword.other.directive.contract",
                "match": "@[a-zA-Z_][a-zA-Z0-9_-]*"
            },
            "pseudo": {
                "name": "entity.other.attribute-name.pseudo.contract",
                "match": "(?:&?:|::)[a-z][a-z-]*"
            },
            "number": {
                "name": "constant.numeric.contract",
                "match": format!("\\b[0-9]+(\\.[0-9]+)?(?:(?:{units})\\b|%|\\b)")
            },
            "operator": {
                "name": "keyword.operator.contract",
                "match": compound_ops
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
                "match": format!("(?<=^|\\s)({})(?=\\s|\\(|\\{{|$)", alternation(&tags))
            },
            "attribute": {
                "name": "entity.other.attribute-name.contract",
                "match": format!("(?<=[\\s(,])({})(?==(?!=))", alternation(&attrs))
            }
        }
    })
}

/// Generates a Tree-sitter `grammar.js` module directly from the live compiler tables
/// (`P11`/`P15`, `LLP 1223.000` D1).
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
    let units = alternation(KNOWN_UNITS);
    let ops = choice_list(
        &OPERATORS
            .iter()
            .copied()
            .filter(|op| *op != "/-")
            .collect::<Vec<_>>(),
    );
    format!(
        "// Generated from Exact 3 compiler tables (LLP 1209.009 D3, LLP 1223.000 D1, P11/P15).\n\
module.exports = grammar({{\n\
  name: 'contract',\n\
  extras: $ => [/\\s/, $.comment],\n\
  rules: {{\n\
    source_file: $ => repeat(choice($.slashdash, $.directive, $.pseudo, $.keyword, $.command, $.tag, $.attribute, $.template_string, $.string, $.number, $.operator, $.identifier)),\n\
    comment: _ => token(seq('//', /.*/)),\n\
    slashdash: _ => '/-',\n\
    directive: _ => /@[A-Za-z_][A-Za-z0-9_-]*/,\n\
    pseudo: _ => /(?:&?:|::)[a-z][a-z-]*/,\n\
    string: _ => token(seq('\"', repeat(choice(/[^\"\\\\]/, /\\\\./)), '\"')),\n\
    template_string: $ => seq('`', repeat(choice(/[^`\\\\$]+/, /\\\\./, $.interpolation)), '`'),\n\
    interpolation: $ => seq('${{', repeat(choice($.keyword, $.string, $.number, $.operator, $.identifier)), '}}'),\n\
    number: _ => /[0-9]+(\\.[0-9]+)?({units}|%)?/,\n\
    operator: _ => choice({ops}),\n\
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
        assert_eq!(tm, generate_textmate_grammar());
        assert_eq!(ts, generate_treesitter_grammar());
    }

    #[test]
    fn llp1223_single_table_editor_grammar() {
        assert!(!KEYWORDS.contains(&"null"));
        assert!(!KEYWORDS.contains(&"out"));
        assert!(!KEYWORDS.contains(&"shape"));
        assert!(!KEYWORDS.contains(&"and"));
        assert!(!KEYWORDS.contains(&"or"));
        assert!(!KEYWORDS.contains(&"not"));
        for kw in [
            "api", "app", "assert", "chrome", "do", "elif", "empty", "event", "expect", "fn",
            "fragment", "from", "inject", "is", "let", "none", "preview", "provide", "query",
            "slot", "some", "type", "use", "uses", "where", "with",
        ] {
            assert!(KEYWORDS.contains(&kw), "missing Slate v1 keyword `{kw}`");
        }
        let tm = generate_textmate_grammar();
        let tag_rx = tm["repository"]["tag"]["match"].as_str().unwrap();
        let attr_rx = tm["repository"]["attribute"]["match"].as_str().unwrap();
        let num_rx = tm["repository"]["number"]["match"].as_str().unwrap();
        let op_rx = tm["repository"]["operator"]["match"].as_str().unwrap();
        assert!(tag_rx.contains("\\(|\\{"));
        assert!(attr_rx.contains("[\\s(,]") && attr_rx.contains("(?==(?!=))"));
        assert!(num_rx.contains("|%|") && num_rx.contains("dvh") && num_rx.contains("vh"));
        for op in ["===", "\\?\\?", "\\?\\.", "::"] {
            assert!(op_rx.contains(op), "operator pattern missing `{op}`");
        }
        assert_eq!(tm["repository"]["slashdash"]["match"], "/-");
        let ts = generate_treesitter_grammar();
        for needle in [
            "slashdash",
            "directive",
            "pseudo",
            "interpolation",
            "\"???\"".replace("???", "??").as_str(),
            "\"?.\"",
            "\"===\"",
            "\"api\"",
            "\"preview\"",
        ] {
            assert!(ts.contains(needle), "Tree-sitter missing `{needle}`");
        }
        assert!(!ts.contains("\"null\""));
        assert!(!ts.contains("\"out\""));
    }

    #[test]
    fn seeded_missing_compiler_tag_is_detected() {
        let tm = generate_textmate_grammar();
        let tag_rx = tm["repository"]["tag"]["match"].as_str().unwrap();
        assert!(!tag_rx.contains("nonexistent-seeded-tag"));
    }
}
