use editor_core::Buffer;
use editor_syntax::*;
fn dump(lang: Lang, src: &str) {
    let b = Buffer::new(src);
    let mut h = Highlighter::new(lang);
    h.reparse(&b, &[]);
    let sp = h.spans_for_lines(&b, 0, b.len_lines());
    println!("=== {:?} errors={}", lang, h.has_errors());
    for (i, l) in sp.iter().enumerate() {
        let t: Vec<char> = b.line_text(i).chars().collect();
        let s: Vec<String> = l.iter().map(|s| format!("{:?}[{}..{}]'{}'", s.kind, s.start_col, s.end_col, t[s.start_col..s.end_col].iter().collect::<String>())).collect();
        println!("{i}: {}", s.join(" "));
    }
}
#[test]
fn dump_all() {
    dump(Lang::Rust, "// héllo\nuse std::fmt;\n#[derive(Debug)]\nstruct Foo<'a> { x: u32, s: &'a str }\nfn main(self, y: i32) -> Vec<String> {\n  let é = \"héé\\n\"; foo(1, 2.5); x.bar(); println!(\"{}\", MAX); let Foo = None; true\n/* a\nb */ }\n");
    dump(Lang::Json, "{\"a\": [1, true, null, \"x\\n\"]}");
    dump(Lang::JavaScript, "// c\nconst f = (a, b) => `t${a}`; class A extends B { m() { return this.x + 1 } }\nfoo(\"s\", /re/g);\n<div id=\"a\">x</div>;");
    dump(Lang::TypeScript, "interface I { a: string; }\nfunction f(x: number): void { const y: Map<string, I> = new Map(); }");
    dump(Lang::Tsx, "const a = <div className=\"x\">{b}</div>;");
    dump(Lang::Python, "# c\ndef foo(a, b=1):\n    \"\"\"doc\n    more\"\"\"\n    return f\"x{a}\" + 'é'\nclass A: pass");
    dump(Lang::Toml, "# c\n[package]\nname = \"x\"\nn = 12\nb = true\narr = [1, 2]");
    dump(Lang::Css, "/* c */\n.a > b { color: #fff; margin: 10px; }\n@media (min-width: 1px) { a { x: y } }");
    dump(Lang::Html, "<!-- c -->\n<div class=\"a\" id=b>text</div>");
    dump(Lang::Bash, "# c\nif [ -f x ]; then echo \"hi $x\" ; fi\nfoo() { ls -l; }");
    dump(Lang::Go, "package main\n// c\nfunc main() { x := 1; fmt.Println(\"a\\n\", `raw\nline`) }\ntype T struct{ A int }");
    dump(Lang::C, "#include <stdio.h>\n/* c\n d */\nint main(void) { char *s = \"a\"; return 0x1F; }\n#define X(a) a");
}
