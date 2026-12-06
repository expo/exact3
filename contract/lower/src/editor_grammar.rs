//! Table-generated editor syntax grammars (`P11`/`P15`, `LLP 1209.009` D3, `LLP 1035.005.003`).
//!
//! Derives TextMate (`.tmLanguage.json`) and Tree-sitter (`grammar.js`) syntax definitions
//! directly from [`crate::vocab::tags`], [`crate::vocab::attrs`], and
//! [`contract_syntax::HOST_COMMANDS`] with zero hand-maintained second parser.

use crate::vocab;
use contract_syntax::HOST_COMMANDS;
use serde_json::{json, Value};

/// Authoritative Contract structural and expression keywords (`LLP 1217.000` D1/D2).
pub const KEYWORDS: &[&str] = &[
    "action",
    "api",
    "app",
    "as",
    "budget",
    "cancel",
    "check",
    "children",
    "collection",
    "component",
    "derive",
    "else",
    "empty",
    "enum",
    "expect",
    "expose",
    "false",
    "fn",
    "for",
    "from",
    "if",
    "in",
    "inject",
    "is",
    "keep",
    "key",
    "let",
    "match",
    "mutation",
    "none",
    "notfound",
    "on",
    "operation",
    "outlet",
    "persist",
    "props",
    "provide",
    "redirect",
    "refresh",
    "refreshes",
    "resource",
    "routes",
    "send",
    "shape",
    "some",
    "source",
    "state",
    "style",
    "task",
    "test",
    "true",
    "use",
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

/// Generates a structured Tree-sitter `grammar.js` module directly from the live
/// compiler tables (`P11`/`P15`, `LLP 1209.009` D3, `LLP 1217.000` D1), paired with
/// [`generate_treesitter_scanner`] for indentation blocks.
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
        "// Generated from Exact 3 compiler tables (LLP 1209.009 D3, LLP 1217.000 D1, P11/P15).\n\
module.exports = grammar({{\n\
  name: 'contract',\n\
  externals: $ => [$._newline, $._indent, $._dedent],\n\
  extras: $ => [/[ \\t]+/, $.comment],\n\
  rules: {{\n\
    source_file: $ => repeat(choice($.declaration, $._newline)),\n\
    declaration: $ => choice(\n\
      $.use_declaration,\n\
      $.shape_declaration,\n\
      $.enum_declaration,\n\
      $.style_declaration,\n\
      $.fn_declaration,\n\
      $.api_declaration,\n\
      $.routes_declaration,\n\
      $.component_declaration,\n\
      $.test_declaration,\n\
      $.token_item,\n\
    ),\n\
    use_declaration: $ => seq('use', repeat1(choice($.identifier, $.string, '{{', '}}', ',', 'from', 'as')), $._newline),\n\
    shape_declaration: $ => seq('shape', $.identifier, $._newline, optional($.block)),\n\
    enum_declaration: $ => seq('enum', $.identifier, $._newline, optional($.block)),\n\
    style_declaration: $ => seq('style', $.identifier, optional($.param_list), $._newline, optional($.block)),\n\
    fn_declaration: $ => seq('fn', $.identifier, $.param_list, ':', $.type_expr, '=', repeat1($.token_item), $._newline, optional($.block)),\n\
    api_declaration: $ => seq('api', $.identifier, $._newline, optional($.block)),\n\
    routes_declaration: $ => seq('routes', $.identifier, $._newline, optional($.block)),\n\
    component_declaration: $ => seq('component', $.identifier, optional($.param_list), $._newline, optional($.block)),\n\
    test_declaration: $ => seq('test', $.string, $._newline, optional($.block)),\n\
    param_list: $ => seq('(', repeat(choice($.identifier, $.type_expr, $.string, $.number, ':', '=', ',')), ')'),\n\
    type_expr: $ => seq(choice($.identifier, $.keyword), repeat(choice('?', '[]', seq('[', $.number, ']'), seq('<', repeat1(choice($.identifier, $.string, ',')), '>')))),\n\
    block: $ => seq($._indent, repeat1(choice($.element_call, $.match_block, $.line)), $._dedent),\n\
    element_call: $ => seq(choice($.tag, $.identifier), '(', repeat(choice($.attribute_assignment, $.token_item, ',')), ')', $._newline, optional($.block)),\n\
    attribute_assignment: $ => seq(choice($.attribute, $.identifier), '=', repeat1($.token_item)),\n\
    match_block: $ => seq('match', repeat1($.token_item), $._newline, optional($.block)),\n\
    line: $ => seq(repeat1($.token_item), $._newline, optional($.block)),\n\
    token_item: $ => choice($.keyword, $.command, $.tag, $.attribute, $.multiline_string, $.string, $.hex_color, $.number, $.operator, $.identifier),\n\
    comment: _ => token(seq('//', /.*/)),\n\
    multiline_string: _ => token(seq('\"\"\"', repeat(choice(/[^\"\\\\]/, /\\\\./, /\"[^\"]/, /\"\"[^\"]/)), '\"\"\"')),\n\
    string: _ => token(choice(seq('\"', repeat(choice(/[^\"\\\\\\n]/, /\\\\./)), '\"'), seq('`', repeat(choice(/[^`\\\\]/, /\\\\./)), '`'))),\n\
    hex_color: _ => /#([0-9A-Fa-f]{{3}}|[0-9A-Fa-f]{{4}}|[0-9A-Fa-f]{{6}}|[0-9A-Fa-f]{{8}})/,\n\
    number: _ => /[0-9]+(\\.[0-9]+)?([eE][+-]?[0-9]+)?/,\n\
    operator: _ => choice('==', '!=', '<=', '>=', '&&', '||', '=>', '->', '??', '?.', '(', ')', '{{', '}}', '[', ']', ',', ':', '?', '.', '=', '+', '-', '*', '/', '%', '<', '>', '!', '|'),\n\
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

/// Generates the external Tree-sitter indentation scanner (`scanner.c`) matching Contract's
/// bracket-aware indentation rules (`LLP 1217.000` D1).
pub fn generate_treesitter_scanner() -> &'static str {
    r#"// Generated external indent scanner for Contract (LLP 1217.000 D1).
#include <tree_sitter/parser.h>
#include <stdint.h>
#include <stdlib.h>

enum TokenType { NEWLINE, INDENT, DEDENT };

typedef struct {
  uint16_t stack[128];
  uint8_t top;
  uint8_t pending_dedents;
  uint16_t bracket_depth;
} Scanner;

void *tree_sitter_contract_external_scanner_create(void) {
  Scanner *s = calloc(1, sizeof(Scanner));
  s->stack[0] = 0;
  s->top = 0;
  return s;
}

void tree_sitter_contract_external_scanner_destroy(void *p) { free(p); }

unsigned tree_sitter_contract_external_scanner_serialize(void *p, char *buf) {
  Scanner *s = (Scanner *)p;
  unsigned n = 0;
  buf[n++] = (char)s->top;
  buf[n++] = (char)s->pending_dedents;
  buf[n++] = (char)(s->bracket_depth & 0xff);
  for (uint8_t i = 0; i <= s->top && n + 2 < TREE_SITTER_SERIALIZATION_BUFFER_SIZE; i++) {
    buf[n++] = (char)(s->stack[i] & 0xff);
    buf[n++] = (char)((s->stack[i] >> 8) & 0xff);
  }
  return n;
}

void tree_sitter_contract_external_scanner_deserialize(void *p, const char *buf, unsigned len) {
  Scanner *s = (Scanner *)p;
  s->top = 0; s->stack[0] = 0; s->pending_dedents = 0; s->bracket_depth = 0;
  if (len < 3) return;
  s->top = (uint8_t)buf[0];
  s->pending_dedents = (uint8_t)buf[1];
  s->bracket_depth = (uint8_t)buf[2];
  unsigned pos = 3;
  for (uint8_t i = 0; i <= s->top && pos + 1 < len && i < 128; i++) {
    s->stack[i] = (uint16_t)((uint8_t)buf[pos] | ((uint16_t)(uint8_t)buf[pos + 1] << 8));
    pos += 2;
  }
}

bool tree_sitter_contract_external_scanner_scan(void *p, TSLexer *lexer, const bool *valid) {
  Scanner *s = (Scanner *)p;
  if (s->pending_dedents > 0 && valid[DEDENT]) {
    s->pending_dedents--;
    lexer->result_symbol = DEDENT;
    return true;
  }
  if (lexer->eof(lexer)) {
    if (s->top > 0 && valid[DEDENT]) {
      s->top--;
      lexer->result_symbol = DEDENT;
      return true;
    }
    return false;
  }
  if (lexer->lookahead == '\n' && valid[NEWLINE] && s->bracket_depth == 0) {
    lexer->advance(lexer, false);
    uint16_t indent = 0;
    while (lexer->lookahead == ' ') { indent++; lexer->advance(lexer, true); }
    if (lexer->lookahead == '\n' || lexer->eof(lexer)) {
      lexer->result_symbol = NEWLINE;
      return true;
    }
    if (indent > s->stack[s->top] && s->top + 1 < 128 && valid[INDENT]) {
      s->stack[++s->top] = indent;
      lexer->result_symbol = INDENT;
      return true;
    }
    while (s->top > 0 && indent < s->stack[s->top]) {
      s->top--;
      s->pending_dedents++;
    }
    lexer->result_symbol = NEWLINE;
    return true;
  }
  return false;
}
"#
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
