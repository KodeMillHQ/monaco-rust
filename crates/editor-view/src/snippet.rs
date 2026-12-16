//! Snippet templates: the `$1`, `${2:default}`, `${3|a,b|}`, `$0` and
//! `$NAME` syntax that language servers and snippet files share.
//!
//! [`expand`] turns a template into plain text plus the tab stops inside it
//! (as char offsets into that text). It is pure: the view decides how to
//! insert the text and walk the stops.

use std::collections::HashMap;

/// A tab stop: every range that shares one index (mirrors) in text order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub index: u32,
    pub ranges: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Expanded {
    pub text: String,
    /// In visiting order: `1, 2, 3…`, then the final stop (`$0`, or the end
    /// of the text when the template has none).
    pub stops: Vec<Stop>,
}

/// Values for `$NAME` variables.
#[derive(Clone, Debug, Default)]
pub struct Vars {
    pub file_name: String,
    pub selected: String,
    pub line: String,
    pub line_number: usize,
}

impl Vars {
    fn get(&self, name: &str) -> Option<String> {
        Some(match name {
            "TM_FILENAME" => self.file_name.clone(),
            "TM_FILENAME_BASE" => self.file_name.rsplit_once('.').map_or(self.file_name.clone(), |(b, _)| b.to_string()),
            "TM_SELECTED_TEXT" => self.selected.clone(),
            "TM_CURRENT_LINE" => self.line.clone(),
            "TM_LINE_NUMBER" => self.line_number.to_string(),
            "TM_LINE_INDEX" => self.line_number.saturating_sub(1).to_string(),
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
enum Node {
    Text(String),
    Stop { index: u32, children: Vec<Node> },
    Var { name: String, children: Vec<Node> },
}

struct Parser {
    s: Vec<char>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        (self.i > start).then(|| self.s[start..self.i].iter().collect::<String>().parse().unwrap_or(u32::MAX))
    }

    fn name(&mut self) -> Option<String> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            self.i += 1;
        }
        (self.i > start && !self.s[start].is_ascii_digit()).then(|| self.s[start..self.i].iter().collect())
    }

    /// Parse until the end, or until the `}` closing a placeholder.
    fn seq(&mut self, nested: bool, nodes: &mut Vec<Node>) {
        let mut text = String::new();
        macro_rules! flush {
            () => {
                if !text.is_empty() {
                    nodes.push(Node::Text(std::mem::take(&mut text)));
                }
            };
        }
        while let Some(c) = self.peek() {
            match c {
                '}' if nested => break,
                '\\' => {
                    self.i += 1;
                    match self.peek() {
                        Some(n @ ('$' | '}' | '\\')) => {
                            text.push(n);
                            self.i += 1;
                        }
                        _ => text.push('\\'),
                    }
                }
                '$' => {
                    let save = self.i;
                    self.i += 1;
                    let node = if self.peek() == Some('{') {
                        self.i += 1;
                        self.braced()
                    } else if let Some(n) = self.number() {
                        Some(Node::Stop { index: n, children: Vec::new() })
                    } else {
                        self.name().map(|name| Node::Var { name, children: Vec::new() })
                    };
                    match node {
                        Some(n) => {
                            flush!();
                            nodes.push(n);
                        }
                        None => {
                            self.i = save + 1;
                            text.push('$');
                        }
                    }
                }
                _ => {
                    text.push(c);
                    self.i += 1;
                }
            }
        }
        flush!();
    }

    /// After `${`.
    fn braced(&mut self) -> Option<Node> {
        let save = self.i;
        let result = if let Some(index) = self.number() {
            match self.peek() {
                Some('}') => {
                    self.i += 1;
                    Some(Node::Stop { index, children: Vec::new() })
                }
                Some(':') => {
                    self.i += 1;
                    let mut children = Vec::new();
                    self.seq(true, &mut children);
                    (self.peek() == Some('}')).then(|| {
                        self.i += 1;
                        Node::Stop { index, children }
                    })
                }
                Some('|') => {
                    // choice: the first option is the default
                    self.i += 1;
                    let mut first = String::new();
                    let mut got_first = false;
                    let mut cur = String::new();
                    while let Some(c) = self.peek() {
                        self.i += 1;
                        match c {
                            '\\' if matches!(self.peek(), Some(',' | '|' | '\\')) => {
                                cur.push(self.peek().unwrap());
                                self.i += 1;
                            }
                            ',' | '|' => {
                                if !got_first {
                                    first = std::mem::take(&mut cur);
                                    got_first = true;
                                } else {
                                    cur.clear();
                                }
                                if c == '|' {
                                    break;
                                }
                            }
                            _ => cur.push(c),
                        }
                    }
                    (self.peek() == Some('}')).then(|| {
                        self.i += 1;
                        Node::Stop { index, children: vec![Node::Text(first)] }
                    })
                }
                _ => None,
            }
        } else if let Some(name) = self.name() {
            match self.peek() {
                Some('}') => {
                    self.i += 1;
                    Some(Node::Var { name, children: Vec::new() })
                }
                Some(':') => {
                    self.i += 1;
                    let mut children = Vec::new();
                    self.seq(true, &mut children);
                    (self.peek() == Some('}')).then(|| {
                        self.i += 1;
                        Node::Var { name, children }
                    })
                }
                _ => None,
            }
        } else {
            None
        };
        if result.is_none() {
            self.i = save;
        }
        result
    }
}

fn flatten(nodes: &[Node], vars: &Vars) -> String {
    let mut s = String::new();
    for n in nodes {
        match n {
            Node::Text(t) => s.push_str(t),
            Node::Stop { children, .. } => s.push_str(&flatten(children, vars)),
            Node::Var { name, children } => s.push_str(&var_text(name, children, vars)),
        }
    }
    s
}

fn var_text(name: &str, children: &[Node], vars: &Vars) -> String {
    match vars.get(name) {
        Some(v) if !v.is_empty() => v,
        Some(_) => flatten(children, vars),
        // an unknown variable leaves its name behind, like other editors do
        None if children.is_empty() => name.to_string(),
        None => flatten(children, vars),
    }
}

fn defaults(nodes: &[Node], vars: &Vars, out: &mut HashMap<u32, String>) {
    for n in nodes {
        match n {
            Node::Stop { index, children } => {
                if !children.is_empty() {
                    out.entry(*index).or_insert_with(|| flatten(children, vars));
                    defaults(children, vars, out);
                }
            }
            Node::Var { children, .. } => defaults(children, vars, out),
            Node::Text(_) => {}
        }
    }
}

struct Emit<'a> {
    text: String,
    len: usize,
    indent: &'a str,
    vars: &'a Vars,
    defaults: HashMap<u32, String>,
    ranges: Vec<(u32, usize, usize)>,
}

impl Emit<'_> {
    fn push(&mut self, t: &str) {
        for ch in t.chars() {
            self.text.push(ch);
            self.len += 1;
            if ch == '\n' {
                self.text.push_str(self.indent);
                self.len += self.indent.chars().count();
            }
        }
    }

    fn nodes(&mut self, nodes: &[Node]) {
        for n in nodes {
            match n {
                Node::Text(t) => self.push(t),
                Node::Stop { index, children } => {
                    let start = self.len;
                    if children.is_empty() {
                        if let Some(d) = self.defaults.get(index).cloned() {
                            self.push(&d);
                        }
                    } else {
                        self.nodes(children);
                    }
                    self.ranges.push((*index, start, self.len));
                }
                Node::Var { name, children } => {
                    let t = var_text(name, children, self.vars);
                    self.push(&t);
                }
            }
        }
    }
}

/// Expand `template`. `indent` is added after every newline so multi-line
/// snippets follow the line they are inserted into.
pub fn expand(template: &str, indent: &str, vars: &Vars) -> Expanded {
    let mut p = Parser { s: template.chars().collect(), i: 0 };
    let mut nodes = Vec::new();
    p.seq(false, &mut nodes);
    let mut d = HashMap::new();
    defaults(&nodes, vars, &mut d);
    let mut e = Emit { text: String::new(), len: 0, indent, vars, defaults: d, ranges: Vec::new() };
    e.nodes(&nodes);
    let end = e.len;
    // group by index in visiting order: 1.. ascending, then 0 (or the end)
    let mut order: Vec<u32> = e.ranges.iter().map(|r| r.0).filter(|&i| i != 0).collect();
    order.sort_unstable();
    order.dedup();
    let mut stops: Vec<Stop> = order
        .into_iter()
        .map(|index| {
            let mut ranges: Vec<(usize, usize)> = e.ranges.iter().filter(|r| r.0 == index).map(|r| (r.1, r.2)).collect();
            ranges.sort_unstable();
            Stop { index, ranges }
        })
        .collect();
    let fin: Vec<(usize, usize)> = e.ranges.iter().filter(|r| r.0 == 0).map(|r| (r.1, r.2)).collect();
    stops.push(Stop { index: 0, ranges: if fin.is_empty() { vec![(end, end)] } else { fin } });
    Expanded { text: e.text, stops }
}

/// A named snippet that expands when its `prefix` is typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub prefix: String,
    pub body: String,
    pub description: String,
}

impl Snippet {
    pub fn new(prefix: &str, description: &str, body: &str) -> Self {
        Self { prefix: prefix.into(), body: body.into(), description: description.into() }
    }
}

/// Small built-in sets per language.
pub fn builtin(lang: editor_syntax::Lang) -> Vec<Snippet> {
    use editor_syntax::Lang::*;
    let s = Snippet::new;
    match lang {
        Rust => vec![
            s("fn", "function", "fn ${1:name}(${2}) ${3:-> ${4:()} }{\n\t$0\n}"),
            s("main", "main function", "fn main() {\n\t$0\n}"),
            s("struct", "struct", "struct ${1:Name} {\n\t${2:field}: ${3:Type},\n}"),
            s("enum", "enum", "enum ${1:Name} {\n\t${2:Variant},\n}"),
            s("impl", "impl block", "impl ${1:Type} {\n\t$0\n}"),
            s("for", "for loop", "for ${1:item} in ${2:iter} {\n\t$0\n}"),
            s("if", "if", "if ${1:cond} {\n\t$0\n}"),
            s("match", "match", "match ${1:value} {\n\t${2:pattern} => ${3:expr},\n\t_ => $0,\n}"),
            s("test", "test function", "#[test]\nfn ${1:name}() {\n\t$0\n}"),
            s("println", "println!", "println!(\"${1:{\\}}\"${2});$0"),
        ],
        JavaScript | TypeScript | Tsx => vec![
            s("function", "function", "function ${1:name}(${2}) {\n\t$0\n}"),
            s("for", "for loop", "for (let ${1:i} = 0; $1 < ${2:n}; $1++) {\n\t$0\n}"),
            s("if", "if", "if (${1:cond}) {\n\t$0\n}"),
            s("class", "class", "class ${1:Name} {\n\tconstructor(${2}) {\n\t\t$0\n\t}\n}"),
            s("log", "console.log", "console.log(${1});$0"),
            s("arrow", "arrow function", "const ${1:name} = (${2}) => {\n\t$0\n};"),
        ],
        Python => vec![
            s("def", "function", "def ${1:name}(${2}):\n\t${0:pass}"),
            s("class", "class", "class ${1:Name}:\n\tdef __init__(self${2}):\n\t\t${0:pass}"),
            s("for", "for loop", "for ${1:item} in ${2:items}:\n\t$0"),
            s("if", "if", "if ${1:cond}:\n\t$0"),
            s("main", "main guard", "if __name__ == \"__main__\":\n\t${0:main()}"),
        ],
        Go => vec![
            s("func", "function", "func ${1:name}(${2}) ${3}{\n\t$0\n}"),
            s("for", "for loop", "for ${1:i} := 0; $1 < ${2:n}; $1++ {\n\t$0\n}"),
            s("if", "if", "if ${1:cond} {\n\t$0\n}"),
            s("iferr", "if err != nil", "if err != nil {\n\treturn ${1:err}\n}$0"),
        ],
        C => vec![
            s("main", "main function", "int main(int argc, char **argv) {\n\t$0\n\treturn 0;\n}"),
            s("for", "for loop", "for (int ${1:i} = 0; $1 < ${2:n}; $1++) {\n\t$0\n}"),
            s("if", "if", "if (${1:cond}) {\n\t$0\n}"),
        ],
        Bash => vec![s("if", "if", "if [[ ${1:cond} ]]; then\n\t$0\nfi"), s("for", "for loop", "for ${1:i} in ${2:list}; do\n\t$0\ndone")],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(t: &str) -> Expanded {
        expand(t, "", &Vars::default())
    }

    fn stops(e: &Expanded) -> Vec<(u32, Vec<(usize, usize)>)> {
        e.stops.iter().map(|s| (s.index, s.ranges.clone())).collect()
    }

    #[test]
    fn plain_text_has_only_the_final_stop_at_the_end() {
        let e = ex("hello");
        assert_eq!(e.text, "hello");
        assert_eq!(stops(&e), [(0, vec![(5, 5)])]);
    }

    #[test]
    fn numbered_stops_and_placeholders() {
        let e = ex("fn ${1:name}(${2:args}) { $0 }");
        assert_eq!(e.text, "fn name(args) {  }");
        assert_eq!(stops(&e), [(1, vec![(3, 7)]), (2, vec![(8, 12)]), (0, vec![(16, 16)])]);
    }

    #[test]
    fn stops_are_visited_in_index_order_not_text_order() {
        let e = ex("$2 and $1");
        assert_eq!(e.stops.iter().map(|s| s.index).collect::<Vec<_>>(), [1, 2, 0]);
    }

    #[test]
    fn mirrors_share_a_stop_and_copy_the_default() {
        let e = ex("for (let ${1:i} = 0; $1 < n; $1++)");
        assert_eq!(e.text, "for (let i = 0; i < n; i++)");
        assert_eq!(e.stops[0].index, 1);
        assert_eq!(e.stops[0].ranges, [(9, 10), (16, 17), (23, 24)]);
    }

    #[test]
    fn choices_use_their_first_option() {
        assert_eq!(ex("${1|one,two,three|} x").text, "one x");
    }

    #[test]
    fn nested_placeholders_expand_inside_the_outer_one() {
        let e = ex("${1:a ${2:b} c}");
        assert_eq!(e.text, "a b c");
        assert_eq!(stops(&e)[0], (1, vec![(0, 5)]));
        assert_eq!(stops(&e)[1], (2, vec![(2, 3)]));
    }

    #[test]
    fn escapes_and_stray_dollars_stay_literal() {
        assert_eq!(ex("cost \\$5 and $ and \\\\ and \\}").text, "cost $5 and $ and \\ and }");
        assert_eq!(ex("${bad").text, "${bad");
    }

    #[test]
    fn variables_resolve_or_fall_back() {
        let v = Vars { file_name: "main.rs".into(), selected: "sel".into(), ..Default::default() };
        assert_eq!(expand("$TM_FILENAME ${TM_FILENAME_BASE} ${TM_SELECTED_TEXT:none}", "", &v).text, "main.rs main sel");
        assert_eq!(expand("${TM_SELECTED_TEXT:none}", "", &Vars::default()).text, "none");
        assert_eq!(ex("$UNKNOWN ${NOPE:dflt}").text, "UNKNOWN dflt");
    }

    #[test]
    fn newlines_pick_up_the_indent_and_offsets_account_for_it() {
        let e = expand("if ($1) {\n\t$0\n}", "    ", &Vars::default());
        assert_eq!(e.text, "if () {\n    \t\n    }");
        assert_eq!(stops(&e), [(1, vec![(4, 4)]), (0, vec![(13, 13)])]);
    }

    #[test]
    fn the_println_snippet_keeps_its_braces() {
        let body = builtin(editor_syntax::Lang::Rust).into_iter().find(|s| s.prefix == "println").unwrap().body;
        let e = expand(&body, "", &Vars::default());
        assert_eq!(e.text, "println!(\"{}\");");
        assert_eq!(e.stops[0].ranges, [(10, 12)], "the placeholder holds the braces");
    }

    #[test]
    fn builtin_sets_parse_cleanly() {
        use editor_syntax::Lang;
        for lang in [Lang::Rust, Lang::JavaScript, Lang::Python, Lang::Go, Lang::C, Lang::Bash] {
            for sn in builtin(lang) {
                let e = expand(&sn.body, "", &Vars::default());
                assert!(!e.text.contains("${") && !e.text.contains("$0"), "{}: {}", sn.prefix, e.text);
            }
        }
    }
}
