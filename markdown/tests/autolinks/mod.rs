//! Bare URLs and the links they sit in.

use super::*;

fn lk(url: &str, flags: u8) -> (&str, u8, &str) {
    (url, flags | LINK, url)
}

fn assert_spans_at(source: &str, reveal: Option<Range>, expected: &[(&str, u8, &str)]) {
    let actual: Vec<_> = style(source, reveal)
        .spans
        .into_iter()
        .map(|s| (utf16(source, s.range), s.style, s.href))
        .collect();
    let want: Vec<_> = expected
        .iter()
        .map(|(text, flags, href)| ((*text).to_owned(), *flags, (*href).to_owned()))
        .collect();
    assert_eq!(actual, want, "{source}");
}

fn assert_spans(source: &str, expected: &[(&str, u8, &str)]) {
    assert_spans_at(source, None, expected);
}

fn link_spans(source: &str) -> Vec<(String, String)> {
    style(source, None)
        .spans
        .into_iter()
        .filter(|s| s.style & LINK != 0)
        .map(|s| (utf16(source, s.range), s.href))
        .collect()
}

#[test]
fn a_bare_url_in_a_link_label_opens_the_links_destination() {
    let to = "https://y.com/z";
    for (source, expected) in [
        (
            "[https://x.com](https://y.com/z)",
            &[("https://x.com", LINK, to)][..],
        ),
        (
            "[see https://x.com now](https://y.com/z)",
            &[("see https://x.com now", LINK, to)],
        ),
        (
            "[**see https://x.com** (https://w.com)](https://y.com/z)",
            &[
                ("see https://x.com", BOLD | LINK, to),
                (" (https://w.com)", LINK, to),
            ],
        ),
        // Brackets that are no link, and the text after one that is.
        (
            "[see https://x.com now] [a](https://y.com/z) https://w.com",
            &[
                lk("https://x.com", 0),
                ("a", LINK, to),
                lk("https://w.com", 0),
            ],
        ),
    ] {
        assert_spans(source, expected);
        let drawn: Vec<_> = pieces(source)
            .into_iter()
            .filter(|p| !p.href.is_empty())
            .map(|p| (p.text, p.href))
            .collect();
        let links: Vec<_> = expected
            .iter()
            .map(|(text, _, href)| ((*text).to_owned(), (*href).to_owned()))
            .collect();
        assert_eq!(drawn, links, "{source}");
    }
}

#[test]
fn bare_urls_just_inside_emphasis_markers_link_per_gfm() {
    let wiki = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
    let (x, ex, com, b, y) = (
        "https://x.dev",
        "https://example.org",
        "https://example.com",
        "https://b.dev",
        "https://y.dev",
    );
    let nested = "https://x.dev/see(https://y.dev)";
    let rnest = "https://x.dev/r(https://y.dev)";
    for m in ["*", "**", "_", "~~"] {
        assert_spans(&format!("{m}{com}"), &[lk(com, 0)]);
    }
    for url in [
        x,
        "https://user:pass@example.com",
        "https://user_name@example.com",
        "https://user@example.com:8080/path",
        "https://user(@example.com/a)",
        "https://example.com/@user",
        "https://name~x@a.dev/doc",
        "https://name~x@a.dev:80/doc",
        "https://name~x@a.dev?q=1",
        "https://name~x@a.dev:80?q=1",
        r"https://name~x@a.dev\",
        nested,
        r"https://x.dev/a\*b",
        r"https://x.dev\",
        r"https://x.dev/a\`code`",
    ] {
        assert_spans(&format!("**{url}**"), &[lk(url, BOLD)]);
    }
    for (s, f, u) in [
        ("*https://example.com*", ITALIC, com),
        ("***https://x.dev***", BOLD | ITALIC, x),
        (
            "Open **http://127.0.0.1:4320**.",
            BOLD,
            "http://127.0.0.1:4320",
        ),
        ("_https://example.org_", ITALIC, ex),
        ("_https://x.dev/a_b_", ITALIC, "https://x.dev/a_b"),
        ("~~https://example.com~~", STRIKE, com),
        ("~https://example.com~", 0, com),
        (&format!("(**{wiki}**)"), BOLD, wiki),
        (&format!("*{wiki}*"), ITALIC, wiki),
        (&format!("_{wiki}_"), ITALIC, wiki),
        ("*https://x.dev/c*d*", ITALIC, "https://x.dev/c*d"),
        (
            "*https://a.dev*https://b.dev*",
            ITALIC,
            "https://a.dev*https://b.dev",
        ),
        ("~~https://x.dev/a~~b~~", STRIKE, "https://x.dev/a~~b"),
        (r"\*https://x.dev", 0, x),
        (r"*https://x.dev\*", ITALIC, r"https://x.dev\"),
        (r"**https://x.dev\\**.", BOLD, r"https://x.dev\\"),
        (r"~~https://x.dev\\~~", STRIKE, r"https://x.dev\\"),
        (r"*https://x.dev/a\*/b*", ITALIC, r"https://x.dev/a\*/b"),
        (r"*https://x.dev/a\\*/b*", ITALIC, r"https://x.dev/a\\*/b"),
        (r"*https://x.dev/a\\* done", ITALIC, r"https://x.dev/a\\"),
        ("😀 **https://x.dev/日本** 😀", BOLD, "https://x.dev/日本"),
        ("**https://example.org**[^web]\n\n[^web]: note", BOLD, ex),
        (
            "_https://x.dev/a_[^web]\n\n[^web]: note",
            ITALIC,
            "https://x.dev/a",
        ),
        ("_https://example.org_ [^web]\n\n[^web]: note", ITALIC, ex),
    ] {
        assert_spans(s, &[lk(u, f)]);
    }
    for (s, u) in [
        ("**https://x.dev**more", "https://x.dev**more"),
        ("**foo_https://x.dev**bar", "https://x.dev**bar"),
        ("~~https://x.dev~~more", "https://x.dev~~more"),
        ("**https://x.dev/a*b**more", "https://x.dev/a*b**more"),
        ("**https://x.dev**@alice", "https://x.dev**@alice"),
        ("**https://x.dev:8080**@alice", "https://x.dev:8080**@alice"),
        ("**https://x.dev**@a.dev:80", "https://x.dev**@a.dev:80"),
        ("~~https://x.dev~~@alice", "https://x.dev~~@alice"),
    ] {
        assert_spans(s, &[lk(u, 0)]);
        assert_eq!(plain(s), s, "{s}");
    }
    for s in ["***https://x.dev**more*", "**_https://x.dev**more_"] {
        assert_spans(s, &[lk("https://x.dev**more", ITALIC)]);
        assert_eq!(plain(s), "**https://x.dev**more", "{s}");
    }
    for (pre, sep, suf, first) in [
        ("https://`see`", " ", "", "https://`see`"),
        ("https://x.dev/[", " ", "", "https://x.dev/["),
        (
            "https://a_b(https://a.dev/[",
            " ",
            "",
            "https://a_b(https://a.dev/[",
        ),
        (
            "https://a_b*https://a.dev/[",
            " ",
            "",
            "https://a_b*https://a.dev/[",
        ),
        (
            "https://a_b(https://a.dev/[a](b)",
            " ",
            "",
            "https://a_b(https://a.dev/[a](b)",
        ),
        ("https://[a](foo[)", " ", "", "https://[a](foo[)"),
        ("https://[a](b \"foo[\")", " ", "", "https://[a](b"),
        ("https://[a](<foo[>)", " ", "", "https://[a]("),
        ("See [a https://x.dev]", " ", "", "https://x.dev]"),
        ("See [(https://x.dev)]", " ", "", "https://x.dev)]"),
        ("See [a https://x.dev]", "\n", "", "https://x.dev]"),
        (r"[see https://x.com/a\\]", " ", "", r"https://x.com/a\\]"),
    ] {
        assert_spans(
            &format!("{pre}{sep}**{b}**{suf}"),
            &[lk(first, 0), lk(b, BOLD)],
        );
    }
    let uamp = "https://x.dev/see(https://y.dev/a";
    for (s, u, tail) in [
        ("**https://x.dev/see(https://y.dev))**", nested, ")"),
        ("**https://x.dev/see(https://y.dev/a&amp;**", uamp, "&amp;"),
        (r"**https://x.dev/a\_**", r"https://x.dev/a\", "_"),
        (r"**https://x.dev\<a**", r"https://x.dev\", "<a"),
        (
            r"**https://x.dev/\<me@example.com>**",
            "https://x.dev/",
            "<me@example.com>",
        ),
        (
            r"**https://x.dev/\<https://y.dev>**",
            "https://x.dev/",
            "<https://y.dev>",
        ),
        (
            r"**https://x.dev/a\\\<me@example.com>**",
            r"https://x.dev/a\\",
            "<me@example.com>",
        ),
    ] {
        assert_spans(s, &[lk(u, BOLD), (tail, BOLD, "")]);
    }
    assert_eq!(
        plain(r"**https://x.dev/\<me@example.com>**"),
        "https://x.dev/<me@example.com>"
    );
    assert_spans(r"_https://example.org_\<me@example.com>", &[lk(ex, ITALIC)]);
    assert_eq!(
        plain(r"_https://example.org_\<me@example.com>"),
        "https://example.org<me@example.com>"
    );
    let (bd, ab, loc) = (|u| lk(u, BOLD), ("a", LINK, "b"), "http://localhost/a");
    let (xa, xbs, im) = (bd("https://x.dev/a"), bd(r"https://x.dev/a\\"), "img.png");
    for (s, a, c) in [
        (
            r"**https://x.dev/a\\![alt](img.png)**",
            xbs,
            ("alt", BOLD | IMAGE, im),
        ),
        (
            r"**https://x.dev/a\\`code`**",
            xbs,
            ("code", BOLD | CODE, ""),
        ),
        (
            r"**https://x.dev/a\\<me@example.com>**",
            xbs,
            ("me@example.com", BOLD | LINK, "mailto:me@example.com"),
        ),
        (r"_https://example.org_\![a](b)", lk(ex, ITALIC), ab),
        ("[a](one two) **https://b.dev**", ("a", LINK, "one"), bd(b)),
        (
            "[[a](one two]) **https://b.dev**",
            ("a", LINK, "one"),
            bd(b),
        ),
        (
            "[a](one <https://x.dev/[>) **https://b.dev**",
            ("a", LINK, "one"),
            bd(b),
        ),
        (
            "**http://localhost/a** **https://a_b.c.d/x**",
            bd(loc),
            bd("https://a_b.c.d/x"),
        ),
        ("**a**https://x.dev", ("a", BOLD, ""), lk(x, 0)),
        (
            "**foo**https://x.dev**bar**",
            ("foo", BOLD, ""),
            lk("https://x.dev**bar", 0),
        ),
        (
            "***before**https://x.dev/a*b",
            ("before", BOLD, ""),
            lk("https://x.dev/a*b", 0),
        ),
        ("**https://x.dev/r(https://y.dev)**[a](b)", bd(rnest), ab),
        (
            "**https://x.dev/[** + **https://b.dev**",
            bd("https://x.dev/["),
            bd(b),
        ),
        ("_https://example.org_[a](b)", lk(ex, ITALIC), ab),
        (
            "![a [b](c)](d[) **https://b.dev**",
            ("a [b](c)", IMAGE, "d["),
            bd(b),
        ),
        (
            "[![a](u)](v[) **https://b.dev**.",
            ("a", IMAGE | LINK, "u"),
            bd(b),
        ),
        (
            "[![a](<https://x.dev>)](v[) **https://b.dev**.",
            ("a", IMAGE | LINK, "https://x.dev"),
            bd(b),
        ),
        ("[[a](u)](v) **https://b.dev**", ("a", LINK, "u"), bd(b)),
        (
            "<https://a.dev/[> **https://b.dev**",
            lk("https://a.dev/[", 0),
            bd(b),
        ),
        (
            "<http://a<https://x.dev/[> **https://b.dev**",
            ("http://a<https://x.dev/[", LINK, "http://a<https://x.dev/["),
            bd(b),
        ),
        (
            "<a[b](u)@x> **https://b.dev**",
            ("a[b](u)@x", LINK, "mailto:a[b](u)@x"),
            bd(b),
        ),
        (
            "[a](<foo\x01bar[>) **https://b.dev**",
            ("a", LINK, "foo\x01bar["),
            bd(b),
        ),
        (
            "[a](foo \"t\x01[\") **https://b.dev**",
            ("a", LINK, "foo"),
            bd(b),
        ),
        (
            "[a](one\u{00A0}two[) **https://b.dev**",
            ("a", LINK, "one"),
            bd(b),
        ),
        (
            "![a](one\u{00A0}two[) **https://b.dev**",
            ("a", IMAGE, "one"),
            bd(b),
        ),
        (
            "**https://x.dev/**[![x](a[)](u)",
            bd("https://x.dev/"),
            ("x", IMAGE, "a["),
        ),
        (
            r"**https://x.dev/**\![![x](a[)](u)",
            bd("https://x.dev/"),
            ("x", IMAGE, "a["),
        ),
        (
            "**https://x.dev/**![a<https://y.dev/[>](u)",
            bd("https://x.dev/"),
            lk("https://y.dev/[", 0),
        ),
    ] {
        assert_spans(s, &[a, c]);
    }
    let d32 = format!("{}[{}", "(".repeat(32), ")".repeat(32));
    assert_spans(
        &format!("[a]({d32}) **https://b.dev**"),
        &[("a", LINK, &d32), bd(b)],
    );
    assert_spans("![^web] **https://b.dev**", &[bd(b)]);
    for (s, a, mid, c) in [
        (
            r"**https://x.dev/a\![alt](img.png)**",
            xa,
            ("!", BOLD, ""),
            ("alt", BOLD | LINK, im),
        ),
        (
            r"**https://x.dev/a\\\![alt](img.png)**",
            xbs,
            ("!", BOLD, ""),
            ("alt", BOLD | LINK, im),
        ),
        (
            r"**https://x.dev/a\``code`**",
            xa,
            ("`", BOLD, ""),
            ("code", BOLD | CODE, ""),
        ),
    ] {
        assert_spans(s, &[a, mid, c]);
    }
    assert_eq!(
        plain(r"**https://x.dev/a\![alt](img.png)**"),
        "https://x.dev/a!alt"
    );
    assert_spans(
        "[see https://`a https://x.com/b`] **https://b.dev**",
        &[lk("https://`a", 0), lk("https://x.com/b`]", 0), lk(b, BOLD)],
    );
    assert_spans(
        "# **https://x.dev**\n\n> *https://y.dev*\n\n- ~~https://z.dev~~",
        &[lk(x, BOLD), lk(y, ITALIC), lk("https://z.dev", STRIKE)],
    );
    assert_eq!(plain(r"**https://x.dev\**"), r"https://x.dev\");
    let fn_def = "\n\n[^web]: note";
    for (s, expected) in [
        ("_https://example.org_[^web]".to_string(), (ex, ITALIC, "")),
        (
            format!("_https://example.org_[^web]{fn_def}"),
            (ex, ITALIC, ""),
        ),
        (format!("**{rnest}**[^web]{fn_def}"), lk(rnest, BOLD)),
        (
            format!(r"_https://example.org_\![^web]{fn_def}"),
            (ex, ITALIC, ""),
        ),
        (
            format!(r"**https://example.org**\![^web]{fn_def}"),
            lk(ex, BOLD),
        ),
        (
            format!(r"_https://x.dev/a_\![^web]{fn_def}"),
            lk("https://x.dev/a", ITALIC),
        ),
    ] {
        let styled = style(&s, None);
        assert_spans(&s, &[expected]);
        assert_eq!(styled.footnotes.len(), 1, "{s}");
        let f = &styled.footnotes[0];
        assert_eq!(
            (f.label.as_str(), f.ordinal, f.references.len()),
            ("web", 1, 1),
            "{s}"
        );
    }
    for (s, a, mid, c) in [
        (
            "https://`a `<https://a.dev/[>` **https://b.dev**",
            lk("https://`a", 0),
            ("<https://a.dev/[>", CODE, ""),
            bd(b),
        ),
        (
            "https://`a `x <https://x.dev/[> ` **https://b.dev**",
            lk("https://`a", 0),
            ("x <https://x.dev/[> ", CODE, ""),
            bd(b),
        ),
        (
            "https://[a](b [c) ]([) **https://b.dev**",
            lk("https://[a](b", 0),
            ("c) ", LINK, "["),
            bd(b),
        ),
        (
            "https://`a `<mailto:[a@b>` **https://b.dev**",
            lk("https://`a", 0),
            ("<mailto:[a@b>", CODE, ""),
            bd(b),
        ),
        (
            r"[ https://a_b\<https://x.dev/]> **https://b.dev**",
            lk(r"https://a_b\", 0),
            lk("https://x.dev/]", 0),
            bd(b),
        ),
        (
            r"https://a_b\\<https://x.dev/[> **https://b.dev**",
            lk(r"https://a_b\\", 0),
            lk("https://x.dev/[", 0),
            bd(b),
        ),
        (
            "https://![a [b](c)](d[) **https://e.dev**",
            lk("https://![a", 0),
            ("b", LINK, "c"),
            bd("https://e.dev"),
        ),
        (
            "https://![a [b](c)](d[) **https://e.dev**]",
            lk("https://![a", 0),
            ("b", LINK, "c"),
            lk("https://e.dev**]", 0),
        ),
        (
            "https://[a [b](c)](d) **https://e.dev**",
            lk("https://[a", 0),
            ("b", LINK, "c"),
            bd("https://e.dev"),
        ),
        (
            "[a `<https://x.dev>`](v[) **https://b.dev**.",
            ("a ", LINK, "v["),
            ("<https://x.dev>", CODE | LINK, "v["),
            bd(b),
        ),
        (
            r"[a \<https://x.dev>](v[) **https://b.dev**.",
            ("a ", LINK, "v["),
            ("<https://x.dev>", LINK, "v["),
            bd(b),
        ),
    ] {
        assert_spans(s, &[a, mid, c]);
    }
}

#[test]
fn marker_preceded_bare_urls_strip_gfm_trailing_punctuation() {
    let ex = "https://example.org";
    let check = |s: &str, u: &str| assert_eq!(link_spans(s), [(u.into(), u.into())], "{s}");
    for p in ".,!?:_~'\");".chars() {
        check(&format!("**{ex}{p}**"), ex);
    }
    let cases = concat!(
        "/a;>/a /a\">/a /a&amp;>/a /a&sup2;>/a /a&hl=en&amp;>/a&hl=en /a&;>/a& ",
        "/a(b))>/a(b) /a_>/a _.> ._> :4320.>:4320 :4320_>:4320 :4320:>:4320",
    );
    for pair in cases.split_whitespace() {
        let (suf, want) = pair.split_once('>').unwrap();
        check(&format!("**{ex}{suf}**"), &format!("{ex}{want}"));
    }
}

#[test]
fn marker_preceded_bare_urls_refuse_brackets_opaque_spans_and_bad_hosts() {
    let bad_hosts = concat!(
        "{host}/path é.test - -a.test a.-b.test a..b .a.b x.test./a x.test_/a x.test_.a x.test._a ",
        "a_b.test a_b x.test:abc x.test:/a x.test:80a @example.com {user}@example.com ",
        "_user@example.com user_@example.com user__name@example.com .(@example.com :pass@example.com ",
        "user:pass@{host} user:pass@a_b.test user(@example.com) user(@example.com:80) ",
        "user(@example.com!.,:) user(@example.com.) user(@example.com&amp;) `host` ",
        "name~x@/doc name*x@/doc name~x@ name~x@{host}/doc name~x@a_b.test/doc ",
        "name~x@:80/doc name~x@a.test:abc/doc name~x@a~b@/doc name~x@a@b.test/doc ",
        "name~x@a~b:bad/doc name~x@a~b/doc name~x@a*b:80/doc name~x@a.test~b:bad/doc ",
        "name~x@a.test:80~b/doc name~x@a.test:bad?q=1 user@a~b:bad/doc user@a~b/doc ",
        "user@a.test:80~b/doc user@a.test~x@/doc ",
        r"x\.test \<me@example.com>",
    );
    for bad in bad_hosts.split_whitespace() {
        let s = format!("**https://{bad}**");
        assert!(link_spans(&s).is_empty(), "{s}");
    }
    for s in [
        "See [**https://example.org**].",
        "See [the docs at\n**https://example.org**].",
        "- See [the docs at\n  **https://example.org**].",
        "[[a] **https://example.org**]",
        "a_https://example.org_[^web]",
        "`*`https://x.dev",
        "`**https://x.dev**`",
        "- `code\n  **https://x.dev**`",
        "![**https://x.dev**](pic.png)",
        "[^*https://x.dev*]",
        "[^*https://x.dev*]: body",
        "See [<https://a.dev/]\u{00A0}q> **https://b.dev**].",
        "[^a<http://y.dev/]> **https://c.dev**]",
        "[^a[b](c]) **https://c.dev**]",
        "[^a<http://y.dev/`>`] **https://c.dev** `",
        "![^a<http://y.dev/]> **https://c.dev**]",
    ] {
        assert!(link_spans(s).is_empty(), "{s}");
    }
    for s in [
        "See [<https://a.dev/]\u{00A0}q> **https://b.dev**].",
        "[^a<http://y.dev/]> **https://c.dev**]",
        "[^a[b](c]) **https://c.dev**]",
        "[^a<http://y.dev/`>`] **https://c.dev** `",
        "![^a<http://y.dev/]> **https://c.dev**]",
    ] {
        let want = if s.contains("b.dev") {
            "https://b.dev"
        } else {
            "https://c.dev"
        };
        assert_spans(s, &[(want, BOLD, "")]);
    }
    for (s, text, flags) in [
        ("**https://**@alice", "https://", BOLD),
        ("_https://_@alice", "https://", ITALIC),
        ("~~https://~~@alice", "https://", STRIKE),
        ("**https://**@example.com", "https://", BOLD),
        ("**https://**@example.com**", "https://", BOLD),
        ("_https://x.dev_@alice", "https://x.dev", ITALIC),
        ("_https://a_.b@example.com", "https://a", ITALIC),
        ("**https://x.dev**@a~b:bad/doc", "https://x.dev", BOLD),
    ] {
        assert_spans(s, &[(text, flags, "")]);
    }
    let (b, y) = ("https://b.dev", "https://y.dev");
    let wiki = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
    for (pre, suf, first) in [
        ("https://[a", "]", "https://[a"),
        ("[see https://x.com/[a](b])", "]", "https://x.com/[a](b])"),
        ("[see https://x.com/[a b](c])", "]", "https://x.com/[a"),
        ("[see https://x.com/[a](<b]>)", "]", "https://x.com/[a]("),
        ("See [a https://x.dev/[0]", "]", "https://x.dev/[0]"),
        (r"[see https://x.com/a\]", "]", r"https://x.com/a\]"),
        ("https://`see", " now`", "https://`see"),
        ("https://x.com/`see", " now`", "https://x.com/`see"),
        ("(https://x.com/`see", " now`", "https://x.com/`see"),
        ("https://x.dev/[a](b)[", "]", "https://x.dev/[a](b)["),
        ("(https://x.dev/[a](b)[", "]", "https://x.dev/[a](b)["),
        ("https://x.dev/`a`[", "]", "https://x.dev/`a`["),
        (
            "https://a_b(https://a.dev/[a](b)[",
            "",
            "https://a_b(https://a.dev/[a](b)[",
        ),
        (
            "https://a_b(https://a.dev/[a](b)[",
            "]",
            "https://a_b(https://a.dev/[a](b)[",
        ),
        (
            "https://a_b(https://a.dev/`[",
            "`",
            "https://a_b(https://a.dev/`[",
        ),
        ("https://**@x.dev/[a", "]", "https://**@x.dev/[a"),
    ] {
        assert_spans(
            &format!("{pre} **{b}**{suf}"),
            &[lk(first, 0), (b, BOLD, "")],
        );
    }
    let (bh, gl) = (("https://", BOLD, ""), ("host", BOLD | LINK, "glossary"));
    let (loc, xd) = ("http://localhost/a", "https://x.dev");
    for (s, a, c) in [
        ("**https://**@x.dev/a(https://y.dev)", bh, lk(y, 0)),
        (
            "**https://**@x.dev/[a **https://y.dev**]",
            bh,
            (y, BOLD, ""),
        ),
        ("**https://[host](glossary)**", bh, gl),
        (
            "[a](foo*https://b.dev)[good](ok)",
            ("a", LINK, "foo*https://b.dev"),
            ("good", LINK, "ok"),
        ),
        (
            "[outer [inner](u) **https://x.dev**]",
            ("inner", LINK, "u"),
            (xd, BOLD, ""),
        ),
        (
            "[a](one two[) **https://b.dev**].",
            ("a", LINK, "one"),
            (b, BOLD, ""),
        ),
        (
            "[a](one\n\"bad[) **https://b.dev**].",
            ("a", LINK, "one"),
            (b, BOLD, ""),
        ),
        (
            "![a](one two[) **https://b.dev**].",
            ("a", IMAGE, "one"),
            (b, BOLD, ""),
        ),
        (
            "[a](one `code) **https://b.dev** `",
            ("a", LINK, "one"),
            (b, BOLD, ""),
        ),
        (
            "https://[a](one two[) **https://b.dev**].",
            lk("https://[a](one", 0),
            (b, BOLD, ""),
        ),
        (
            "[[a](u)](v[) **https://b.dev**].",
            ("a", LINK, "u"),
            (b, BOLD, ""),
        ),
        (
            "[![a [b](c)](u)](v[) **https://b.dev**].",
            ("a [b](c)", IMAGE | LINK, "u"),
            (b, BOLD, ""),
        ),
        (
            "<a[@x> **https://b.dev**].",
            ("a[@x", LINK, "mailto:a[@x"),
            (b, BOLD, ""),
        ),
        (
            "<a@x[> **https://b.dev**].",
            ("a@x[", LINK, "mailto:a@x["),
            (b, BOLD, ""),
        ),
        (
            "<a@b@c[> **https://b.dev**].",
            ("a@b@c[", LINK, "mailto:a@b@c["),
            (b, BOLD, ""),
        ),
        (
            "<12:a[> **https://b.dev**].",
            ("12:a[", LINK, "12:a["),
            (b, BOLD, ""),
        ),
        (
            "<http://a<b[> **https://b.dev**].",
            ("http://a<b[", LINK, "http://a<b["),
            (b, BOLD, ""),
        ),
        (
            "<http://a\x01[> **https://b.dev**].",
            ("http://a\x01[", LINK, "http://a\x01["),
            (b, BOLD, ""),
        ),
        (
            "[a](foo\x01bar[) **https://b.dev**].",
            ("a", LINK, "foo\x01bar["),
            (b, BOLD, ""),
        ),
        (
            "[a](foo\x7Fbar[) **https://b.dev**].",
            ("a", LINK, "foo\x7Fbar["),
            (b, BOLD, ""),
        ),
        (
            "[a](foo\x01bar[ \"t\") **https://b.dev**].",
            ("a", LINK, "foo\x01bar["),
            (b, BOLD, ""),
        ),
        (
            "[a](foo\x01bar[ ) **https://b.dev**].",
            ("a", LINK, "foo\x01bar["),
            (b, BOLD, ""),
        ),
        (
            "[a](\x0Cfoo[) **https://b.dev**].",
            ("a", LINK, "foo["),
            (b, BOLD, ""),
        ),
        (
            "https://[a](foo\x01bar[) **https://b.dev**].",
            lk("https://[a](foo\x01bar[)", 0),
            (b, BOLD, ""),
        ),
        (
            "![a](foo\x01bar[) **https://b.dev**].",
            ("a", IMAGE, "foo\x01bar["),
            (b, BOLD, ""),
        ),
        (
            "[a](foo[ \u{00A0}) **https://b.dev**]",
            ("a", LINK, "foo["),
            (b, BOLD, ""),
        ),
        (
            "[a](\u{00A0} foo[) **https://b.dev**]",
            ("a", LINK, "foo["),
            (b, BOLD, ""),
        ),
        (
            "[a <http:>](v[) **https://b.dev**].",
            ("a <http:>", LINK, "v["),
            (b, BOLD, ""),
        ),
        (
            "![<http://a.dev/](c[)> **https://e.dev**]",
            ("<http://a.dev/", IMAGE, "c["),
            ("https://e.dev", BOLD, ""),
        ),
        (
            "![[a](b](c[)) **https://e.dev**]",
            ("[a](b", IMAGE, "c["),
            ("https://e.dev", BOLD, ""),
        ),
        (
            "![![a](b](c[)) **https://e.dev**]",
            ("![a](b", IMAGE, "c["),
            ("https://e.dev", BOLD, ""),
        ),
        (
            "![ <http://a.dev/`> ` ](c) **https://e.dev** `",
            (" <http://a.dev/`> ` ", IMAGE, "c"),
            ("https://e.dev", BOLD, ""),
        ),
        ("http://localhost/a https://x.dev_", lk(loc, 0), lk(xd, 0)),
    ] {
        assert_spans(s, &[a, c]);
    }
    let d33 = format!("{}[{}", "(".repeat(33), ")".repeat(33));
    assert_spans(
        &format!("[a]({d33}) **https://b.dev**]."),
        &[("a", LINK, &d33), (b, BOLD, "")],
    );
    for (s, target) in [
        ("[![![a](b](u))](v[) **https://e.dev**]", "https://e.dev"),
        (
            "[![ ![a](b`) ` ](u) ` ](w[) **https://e.dev**]",
            "https://e.dev",
        ),
        ("[![![a](b](u))](v) **https://e.dev**]", "https://e.dev"),
        (
            "[<http://a.dev/`> `](d) **https://e.dev** `",
            "https://e.dev",
        ),
    ] {
        let spans: Vec<_> = style(s, None)
            .spans
            .into_iter()
            .map(|sp| (utf16(s, sp.range), sp.style, sp.href))
            .collect();
        assert_eq!(
            spans.last(),
            Some(&(target.to_owned(), BOLD, String::new())),
            "{s}: {spans:?}"
        );
    }
    // Nested crossing images/code spans with no URLs must not panic in debug mode.
    for s in [
        "[![![a](b](u)[<x>](z)) <y> [b](v)](w)",
        "[![ ![a](b`) ` ](u) [<x>](z) ` <y> [b](v)](w)",
    ] {
        assert!(!style(s, None).spans.is_empty(), "{s}");
    }
    assert_spans(
        "[**https://x.dev**](https://other.org)",
        &[("https://x.dev", BOLD | LINK, "https://other.org")],
    );
    for (s, a, mid, c) in [
        (
            "[see https://x.com/`a] **https://b.dev** ` **https://c.dev**]",
            lk("https://x.com/`a]", 0),
            (b, BOLD, ""),
            ("https://c.dev", BOLD, ""),
        ),
        (
            "[see https://`a https://x.com/b]` **https://b.dev**]",
            lk("https://`a", 0),
            lk("https://x.com/b]`", 0),
            (b, BOLD, ""),
        ),
        (
            "https://`a `[` **https://b.dev**]",
            lk("https://`a", 0),
            ("[", CODE, ""),
            (b, BOLD, ""),
        ),
        (
            "https://`a `x` **https://b.dev** `",
            lk("https://`a", 0),
            ("x", CODE, ""),
            (b, BOLD, ""),
        ),
        (
            "https://`a <https://x.dev`[> **https://b.dev**]",
            lk("https://`a", 0),
            lk("https://x.dev`[", 0),
            (b, BOLD, ""),
        ),
        (
            "https://[a](b \"[c)\") ]([) **https://b.dev**]",
            lk("https://[a](b", 0),
            ("c)\") ", LINK, "["),
            (b, BOLD, ""),
        ),
        (
            "[ https://`a `x <https://x.dev/]> ` **https://b.dev**]",
            lk("https://`a", 0),
            ("x <https://x.dev/]> ", CODE, ""),
            (b, BOLD, ""),
        ),
        (
            r"https://a_b\<https://x.dev/[> **https://b.dev**]",
            lk(r"https://a_b\", 0),
            lk("https://x.dev/[", 0),
            (b, BOLD, ""),
        ),
        (
            r"https://a_b\\\<https://x.dev/[> **https://b.dev**]",
            lk(r"https://a_b\\\", 0),
            lk("https://x.dev/[", 0),
            (b, BOLD, ""),
        ),
        (
            "https://x.dev/`a `[` **https://b.dev**]",
            lk("https://x.dev/`a", 0),
            ("[", CODE, ""),
            (b, BOLD, ""),
        ),
        (
            r"https://x.dev/a\<https://y.dev/[> **https://b.dev**]",
            lk(r"https://x.dev/a\", 0),
            lk("https://y.dev/[", 0),
            (b, BOLD, ""),
        ),
        (
            "https://[a [b](c)](d[) **https://e.dev**]",
            lk("https://[a", 0),
            ("b", LINK, "c"),
            ("https://e.dev", BOLD, ""),
        ),
        (
            "https://[a <https://x.dev>](d[) **https://e.dev**]",
            lk("https://[a", 0),
            lk("https://x.dev", 0),
            ("https://e.dev", BOLD, ""),
        ),
        (
            "[a <me@example.com>](v[) **https://b.dev**].",
            ("a ", LINK, "v["),
            ("me@example.com", LINK, "mailto:me@example.com"),
            (b, BOLD, ""),
        ),
        (
            "https://`a `<a[@x> **https://b.dev**].",
            lk("https://`a", 0),
            ("a[@x", LINK, "mailto:a[@x"),
            (b, BOLD, ""),
        ),
        (
            r"https://a_b\<a[@x> **https://b.dev**].",
            lk(r"https://a_b\", 0),
            ("a[@x", LINK, "mailto:a[@x"),
            (b, BOLD, ""),
        ),
        (
            "https://x.dev/![<http://a.dev/](c[)> **https://e.dev**]",
            lk("https://x.dev/![", 0),
            lk("http://a.dev/](c[)", 0),
            ("https://e.dev", BOLD, ""),
        ),
    ] {
        assert_spans(s, &[a, mid, c]);
    }
    assert_spans(
        "https://`a `[` **https://b.dev**] ` **https://c.dev**]",
        &[
            lk("https://`a", 0),
            ("[", CODE, ""),
            (b, BOLD, ""),
            ("https://c.dev", BOLD, ""),
        ],
    );
    assert_spans(&format!("_foo {wiki}"), &[lk(wiki, 0)]);
}

#[test]
fn marker_preceded_bare_urls_stay_linear_and_reveal_cleanly() {
    let check_bounds = |s: &str, styled: &Styled| {
        assert!(styled
            .spans
            .windows(2)
            .all(|w| w[0].range.end <= w[1].range.start));
        let bytes: usize = styled.spans.iter().map(|s| s.href.len()).sum();
        assert!(bytes <= s.len(), "href bytes {bytes} > {}", s.len());
    };
    let (r, c) = ("[^a".repeat(2_000), "]".repeat(2_000));
    for s in [
        "*https://".repeat(4_000),
        "~https://a.b!".repeat(4_000),
        format!("~https://a.b{}", ")".repeat(4_000)),
        "_https://a".repeat(4_000),
        format!("*https://x.dev/{r} {c}"),
        format!("{}{}", "_https://a_".repeat(2_000), ")".repeat(2_000)),
        "*https://a(@b)".repeat(4_000),
        r"**https://x.dev/a\_b** ".repeat(4_000),
        "https://a_b(".repeat(4_000),
        format!("https://`a `{}a>`", "<".repeat(4_000)),
        format!(r"**https://x.dev/{}a>", r"\<".repeat(4_000)),
        format!("{}{}", "[a](one two ".repeat(4_000), ")".repeat(4_000)),
        format!("{}a{}", "[<".repeat(4_000), "](v)".repeat(4_000)),
        format!("{}a{}", "[".repeat(4_000), "](v)".repeat(4_000)),
        format!("{}[a](u){}", "[x ".repeat(4_000), "](v)".repeat(4_000)),
        format!("{}a>", "<http:".repeat(4_000)),
        format!("{}@b> mailto:", "<a".repeat(4_000)),
        format!("{}{}", "[a](x\x01 ".repeat(4_000), ")".repeat(4_000)),
        format!(
            "{}{}{}{}",
            "[![![a](b](u)".repeat(4_000),
            ")".repeat(4_000),
            "[x](y)",
            "](w)".repeat(4_000)
        ),
    ] {
        check_bounds(&s, &style(&s, None));
    }
    // Nested rejected destinations must stay within a constant factor of flat
    // rejected destinations at both 4k and 8k (catches O(n^2) suffix rescans).
    for (prefix, open, close, label) in [
        ("https://", "[a](", ")", "url"),
        ("", "[a](", ")", "plain"),
        ("https://", "[a]( ", " )", "url-ws"),
        ("", "[a](x ", ")", "plain-ws-x"),
        ("https://", "[a](x ", ")", "url-ws-x"),
    ] {
        for n in [4_000, 8_000] {
            let nested = format!("{prefix}{}u\nz{}", open.repeat(n), close.repeat(n));
            let flat = format!("{prefix}{}", format!("{open}u\nz{close}").repeat(n));
            let mut best = (std::time::Duration::MAX, std::time::Duration::ZERO);
            for _ in 0..3 {
                let t0 = std::time::Instant::now();
                let s_flat = style(&flat, None);
                let flat_t = t0.elapsed();
                let t1 = std::time::Instant::now();
                let s_nest = style(&nested, None);
                let nest_t = t1.elapsed();
                check_bounds(&flat, &s_flat);
                check_bounds(&nested, &s_nest);
                let limit = flat_t.max(std::time::Duration::from_millis(2)) * 12;
                if nest_t <= limit {
                    best = (nest_t, limit);
                    break;
                }
                if nest_t < best.0 {
                    best = (nest_t, limit);
                }
                if nest_t > std::time::Duration::from_secs(1) {
                    break;
                }
            }
            assert!(
                best.0 <= best.1,
                "{label} nested destination scan at n={n} took {:?} (limit {:?})",
                best.0,
                best.1
            );
        }
    }
    let mk = ("**", MARKER, "");
    assert_spans_at(
        r"**https://x.dev\**",
        Some(Range::caret(5)),
        &[mk, lk(r"https://x.dev\", BOLD), mk],
    );
}
