//! Server-side bounded TeX-subset parser -> structural `MathBox` AST + `VectorScene` rules
//! (`LLP 1210.000` D6.1, S3b). Clients never link a TeX parser (`P18`).

use exact_sdui_wire::math_layout::{
    encode_math_ast, validate_math_ast, MathBox, MathLayout, MAX_MATH_DEPTH, MAX_MATH_NODES,
};
use exact_vector::record::{
    try_encode, validate_runtime_wire, Align, Cap, Geometry, Join, Node, Paint, Record, Seg, Shape,
};

pub const MAX_TEX_INPUT_BYTES: usize = 4_096;

/// Parse a bounded TeX math subset into a validated `MathBox` AST.
pub fn parse_tex_to_math_ast(tex: &str) -> Result<MathBox, String> {
    if tex.len() > MAX_TEX_INPUT_BYTES {
        return Err("TeX input exceeds 4 KiB ceiling".into());
    }
    let tokens = tokenize(tex)?;
    let mut p = Parser {
        tokens: &tokens,
        pos: 0,
        nodes: 0,
    };
    let ast = p.parse_row(0, None)?;
    if let Some(extra) = p.peek() {
        return Err(format!("unexpected trailing TeX token: {extra:?}"));
    }
    validate_math_ast(&ast).map_err(|e| format!("math AST ceiling exceeded: {e:?}"))?;
    Ok(ast)
}

/// Parse TeX and encode directly to binary `MathBox` bytes for `NodeAttr::MathAst`.
pub fn compile_tex_to_wire(tex: &str) -> Result<Vec<u8>, String> {
    let ast = parse_tex_to_math_ast(tex)?;
    encode_math_ast(&ast).map_err(|e| format!("math AST encode refused: {e:?}"))
}

/// Lower native `MathLayout` rules (fraction bars & radical polylines) into a validated `VectorRecord`.
pub fn lower_math_rules_to_vector(layout: &MathLayout) -> Result<Vec<u8>, String> {
    let mut nodes = Vec::with_capacity(layout.rules.len());
    for rule in &layout.rules {
        if rule.points.len() < 2 {
            continue;
        }
        let mut segs = Vec::with_capacity(rule.points.len());
        for (i, &(x, y)) in rule.points.iter().enumerate() {
            segs.push(if i == 0 {
                Seg::Move(x, y)
            } else {
                Seg::Line(x, y)
            });
        }
        nodes.push(Node {
            parent: None,
            transform: None,
            opacity: 1.0,
            shape: Some(Shape {
                geometry: Geometry::Path(segs),
                fill: Paint::None,
                fill_opacity: 1.0,
                even_odd: false,
                stroke: Paint::Current,
                stroke_opacity: 1.0,
                width: rule.thickness.clamp(0.5, 64.0),
                cap: Cap::Round,
                join: Join::Round,
                miter: 4.0,
                dashes: Vec::new(),
                dash_offset: 0.0,
            }),
        });
    }
    let rec = Record {
        view_box: Some([0.0, 0.0, layout.width.max(1.0), layout.height.max(1.0)]),
        align: Align::Fit(1, 1),
        slice: false,
        label: None,
        nodes,
        rows: Vec::new(),
    };
    let wire = try_encode(&rec)?;
    validate_runtime_wire(&wire).map_err(|e| format!("math rule vector rejected: {e}"))?;
    Ok(wire)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Caret,
    Underscore,
    Amp,
    DoubleSlash,
    Cmd(String),
    Number(String),
    Ident(String),
    Op(String),
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        match ch {
            '{' => {
                out.push(Tok::LBrace);
                i += 1;
            }
            '}' => {
                out.push(Tok::RBrace);
                i += 1;
            }
            '[' => {
                out.push(Tok::LBracket);
                i += 1;
            }
            ']' => {
                out.push(Tok::RBracket);
                i += 1;
            }
            '^' => {
                out.push(Tok::Caret);
                i += 1;
            }
            '_' => {
                out.push(Tok::Underscore);
                i += 1;
            }
            '&' => {
                out.push(Tok::Amp);
                i += 1;
            }
            '\\' => {
                if i + 1 < chars.len() && chars[i + 1] == '\\' {
                    out.push(Tok::DoubleSlash);
                    i += 2;
                    continue;
                }
                i += 1;
                let start = i;
                while i < chars.len() && chars[i].is_ascii_alphabetic() {
                    i += 1;
                }
                if i == start {
                    if i < chars.len() {
                        out.push(Tok::Op(chars[i].to_string()));
                        i += 1;
                    }
                } else {
                    let cmd: String = chars[start..i].iter().collect();
                    out.push(Tok::Cmd(cmd));
                }
            }
            c if c.is_ascii_digit() => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                out.push(Tok::Number(chars[start..i].iter().collect()));
            }
            c if c.is_ascii_alphabetic() => {
                out.push(Tok::Ident(c.to_string()));
                i += 1;
            }
            c => {
                out.push(Tok::Op(c.to_string()));
                i += 1;
            }
        }
        if out.len() > MAX_MATH_NODES * 4 {
            return Err("TeX token budget exceeded".into());
        }
    }
    Ok(out)
}

struct Parser<'a> {
    tokens: &'a [Tok],
    pos: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Tok> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&'a Tok> {
        let t = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(t)
    }

    fn bump_node(&mut self, depth: usize) -> Result<(), String> {
        if depth > MAX_MATH_DEPTH {
            return Err("math nesting exceeds depth 12".into());
        }
        self.nodes += 1;
        if self.nodes > MAX_MATH_NODES {
            return Err("math node count exceeds 256".into());
        }
        Ok(())
    }

    fn parse_row(&mut self, depth: usize, stop_cmd: Option<&str>) -> Result<MathBox, String> {
        self.bump_node(depth)?;
        let mut items = Vec::new();
        while let Some(tok) = self.peek() {
            match tok {
                Tok::RBrace | Tok::Amp | Tok::DoubleSlash => break,
                Tok::Cmd(c) if stop_cmd == Some(c.as_str()) => break,
                Tok::Cmd(c) if c == "end" => break,
                _ => items.push(self.parse_scripted(depth + 1)?),
            }
        }
        if items.len() == 1 {
            Ok(items.pop().unwrap())
        } else {
            Ok(MathBox::Row(items))
        }
    }

    fn parse_scripted(&mut self, depth: usize) -> Result<MathBox, String> {
        let base = self.parse_atom(depth)?;
        let mut sub: Option<MathBox> = None;
        let mut sup: Option<MathBox> = None;
        loop {
            match self.peek() {
                Some(Tok::Underscore) if sub.is_none() => {
                    self.next();
                    sub = Some(self.parse_atom(depth + 1)?);
                }
                Some(Tok::Caret) if sup.is_none() => {
                    self.next();
                    sup = Some(self.parse_atom(depth + 1)?);
                }
                _ => break,
            }
        }
        Ok(match (sub, sup) {
            (None, None) => base,
            (Some(s), None) => MathBox::Sub {
                base: Box::new(base),
                sub: Box::new(s),
            },
            (None, Some(p)) => MathBox::Sup {
                base: Box::new(base),
                sup: Box::new(p),
            },
            (Some(s), Some(p)) => MathBox::SubSup {
                base: Box::new(base),
                sub: Box::new(s),
                sup: Box::new(p),
            },
        })
    }

    fn parse_group(&mut self, depth: usize) -> Result<MathBox, String> {
        match self.peek() {
            Some(Tok::LBrace) => {
                self.next();
                let inner = self.parse_row(depth + 1, None)?;
                match self.next() {
                    Some(Tok::RBrace) => Ok(inner),
                    _ => Err("unclosed `{` in TeX math".into()),
                }
            }
            _ => self.parse_atom(depth + 1),
        }
    }

    fn parse_atom(&mut self, depth: usize) -> Result<MathBox, String> {
        self.bump_node(depth)?;
        let tok = self
            .next()
            .ok_or_else(|| "unexpected end of TeX math".to_string())?;
        match tok {
            Tok::LBrace => {
                let inner = self.parse_row(depth + 1, None)?;
                match self.next() {
                    Some(Tok::RBrace) => Ok(inner),
                    _ => Err("unclosed `{` in TeX math".into()),
                }
            }
            Tok::Number(s) => Ok(MathBox::Number(s.clone())),
            Tok::Ident(s) => Ok(MathBox::Ident(s.clone())),
            Tok::Op(s) => Ok(MathBox::Op(s.clone())),
            Tok::LBracket => Ok(MathBox::Op("[".into())),
            Tok::RBracket => Ok(MathBox::Op("]".into())),
            Tok::Cmd(cmd) => self.parse_cmd(cmd, depth),
            _ => Err(format!("unexpected token in TeX math: {tok:?}")),
        }
    }

    fn parse_cmd(&mut self, cmd: &str, depth: usize) -> Result<MathBox, String> {
        match cmd {
            "frac" => {
                let num = self.parse_group(depth + 1)?;
                let den = self.parse_group(depth + 1)?;
                Ok(MathBox::Frac {
                    num: Box::new(num),
                    den: Box::new(den),
                })
            }
            "sqrt" => {
                let index = if matches!(self.peek(), Some(Tok::LBracket)) {
                    self.next();
                    let mut idx_items = Vec::new();
                    while let Some(t) = self.peek() {
                        if matches!(t, Tok::RBracket) {
                            break;
                        }
                        idx_items.push(self.parse_atom(depth + 1)?);
                    }
                    if !matches!(self.next(), Some(Tok::RBracket)) {
                        return Err("unclosed `[` in \\sqrt".into());
                    }
                    Some(Box::new(if idx_items.len() == 1 {
                        idx_items.pop().unwrap()
                    } else {
                        MathBox::Row(idx_items)
                    }))
                } else {
                    None
                };
                let body = self.parse_group(depth + 1)?;
                Ok(MathBox::Sqrt {
                    body: Box::new(body),
                    index,
                })
            }
            "text" | "mathrm" => {
                let inner = self.parse_group(depth + 1)?;
                Ok(MathBox::Text(flatten_text(&inner)))
            }
            "left" => {
                let open = self.take_delim()?;
                let body = self.parse_row(depth + 1, Some("right"))?;
                if !matches!(self.next(), Some(Tok::Cmd(c)) if c == "right") {
                    return Err("missing \\right delimiter".into());
                }
                let close = self.take_delim()?;
                Ok(MathBox::Delimited {
                    open,
                    body: Box::new(body),
                    close,
                })
            }
            "begin" => self.parse_matrix(depth + 1),
            _ => {
                if let Some((is_op, sym)) = tex_symbol(cmd) {
                    Ok(if is_op {
                        MathBox::Op(sym.into())
                    } else {
                        MathBox::Ident(sym.into())
                    })
                } else {
                    Err(format!("unsupported TeX command \\{cmd}"))
                }
            }
        }
    }

    fn take_delim(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Tok::Op(s)) => Ok(if s == "." { String::new() } else { s.clone() }),
            Some(Tok::LBracket) => Ok("[".into()),
            Some(Tok::RBracket) => Ok("]".into()),
            Some(Tok::Cmd(c)) if c == "lbrace" => Ok("{".into()),
            Some(Tok::Cmd(c)) if c == "rbrace" => Ok("}".into()),
            _ => Err("expected delimiter after \\left/\\right".into()),
        }
    }

    fn parse_matrix(&mut self, depth: usize) -> Result<MathBox, String> {
        let env = flatten_text(&self.parse_group(depth + 1)?);
        let (open, close) = match env.as_str() {
            "matrix" => ("", ""),
            "pmatrix" => ("(", ")"),
            "bmatrix" => ("[", "]"),
            _ => return Err(format!("unsupported TeX environment `{env}`")),
        };
        let mut rows = Vec::new();
        let mut cur_row = Vec::new();
        loop {
            cur_row.push(self.parse_row(depth + 1, None)?);
            match self.peek() {
                Some(Tok::Amp) => {
                    self.next();
                }
                Some(Tok::DoubleSlash) => {
                    self.next();
                    rows.push(core::mem::take(&mut cur_row));
                }
                Some(Tok::Cmd(c)) if c == "end" => {
                    self.next();
                    let end_env = flatten_text(&self.parse_group(depth + 1)?);
                    if end_env != env {
                        return Err("mismatched \\end environment".into());
                    }
                    rows.push(cur_row);
                    break;
                }
                _ => return Err("unclosed matrix environment".into()),
            }
        }
        let mat = MathBox::Matrix { rows };
        if open.is_empty() && close.is_empty() {
            Ok(mat)
        } else {
            Ok(MathBox::Delimited {
                open: open.into(),
                body: Box::new(mat),
                close: close.into(),
            })
        }
    }
}

fn flatten_text(b: &MathBox) -> String {
    match b {
        MathBox::Ident(s) | MathBox::Number(s) | MathBox::Op(s) | MathBox::Text(s) => s.clone(),
        MathBox::Row(items) => items.iter().map(flatten_text).collect::<String>(),
        _ => String::new(),
    }
}

fn tex_symbol(cmd: &str) -> Option<(bool, &'static str)> {
    Some(match cmd {
        "alpha" => (false, "α"),
        "beta" => (false, "β"),
        "gamma" => (false, "γ"),
        "delta" => (false, "δ"),
        "epsilon" => (false, "ε"),
        "theta" => (false, "θ"),
        "lambda" => (false, "λ"),
        "mu" => (false, "μ"),
        "pi" => (false, "π"),
        "sigma" => (false, "σ"),
        "phi" => (false, "φ"),
        "omega" => (false, "ω"),
        "Delta" => (false, "Δ"),
        "Sigma" => (false, "Σ"),
        "Omega" => (false, "Ω"),
        "infty" => (false, "∞"),
        "sum" => (true, "∑"),
        "prod" => (true, "∏"),
        "int" => (true, "∫"),
        "lim" => (true, "lim"),
        "pm" => (true, "±"),
        "times" => (true, "×"),
        "cdot" => (true, "·"),
        "div" => (true, "÷"),
        "le" | "leq" => (true, "≤"),
        "ge" | "geq" => (true, "≥"),
        "neq" | "ne" => (true, "≠"),
        "approx" => (true, "≈"),
        "to" | "rightarrow" => (true, "→"),
        "leftarrow" => (true, "←"),
        _ => return None,
    })
}
