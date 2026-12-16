//! Bracket-pair colourization: every bracket gets a colour by nesting depth,
//! and brackets without a partner are flagged. Brackets inside strings and
//! comments are ignored (decided by the syntax highlighter).

use editor_core::Buffer;
use editor_syntax::{Highlighter, TokenKind};

/// Marker level for a bracket that has no partner.
pub const UNMATCHED: u8 = u8::MAX;
/// Number of distinct nesting colours.
pub const LEVELS: u8 = 3;
/// Documents longer than this are not scanned.
pub const MAX_LINES: usize = 30_000;

/// `(char offset, level)` of every bracket, ascending by offset. `level` is
/// the nesting depth modulo [`LEVELS`], or [`UNMATCHED`].
pub fn compute(buf: &Buffer, hl: &Highlighter) -> Vec<(usize, u8)> {
    let lines = buf.len_lines();
    if lines > MAX_LINES {
        return Vec::new();
    }
    let spans = hl.spans_for_lines(buf, 0, lines);
    let mut out: Vec<(usize, u8)> = Vec::new();
    // (bracket char, index into `out`)
    let mut stack: Vec<(char, usize)> = Vec::new();
    for line in 0..lines {
        let text = buf.line_text(line);
        if !text.contains(['(', ')', '[', ']', '{', '}']) {
            continue;
        }
        let ls = buf.line_start(line);
        let sp = spans.get(line).map(Vec::as_slice).unwrap_or(&[]);
        let mut k = 0;
        for (col, ch) in text.chars().enumerate() {
            if !matches!(ch, '(' | ')' | '[' | ']' | '{' | '}') {
                continue;
            }
            while k < sp.len() && sp[k].end_col <= col {
                k += 1;
            }
            if sp.get(k).is_some_and(|s| s.start_col <= col && matches!(s.kind, TokenKind::String | TokenKind::Comment | TokenKind::Escape)) {
                continue;
            }
            match ch {
                '(' | '[' | '{' => {
                    out.push((ls + col, (stack.len() % LEVELS as usize) as u8));
                    stack.push((ch, out.len() - 1));
                }
                _ => {
                    let want = match ch {
                        ')' => '(',
                        ']' => '[',
                        _ => '{',
                    };
                    match stack.last() {
                        Some(&(open, i)) if open == want => {
                            out.push((ls + col, out[i].1));
                            stack.pop();
                        }
                        _ => out.push((ls + col, UNMATCHED)),
                    }
                }
            }
        }
    }
    for (_, i) in stack {
        out[i].1 = UNMATCHED;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_syntax::Lang;

    fn levels(src: &str) -> Vec<(char, u8)> {
        let buf = Buffer::new(src);
        let mut hl = Highlighter::new(Lang::Rust);
        hl.reparse_full(&buf);
        let chars: Vec<char> = src.chars().collect();
        compute(&buf, &hl).into_iter().map(|(o, l)| (chars[o], l)).collect()
    }

    #[test]
    fn nesting_depth_picks_the_colour_and_partners_share_it() {
        let l = levels("fn f() { let a = [(1)]; }");
        // ( ) { [ ( ) ] }  -> depths 0 0 0 1 2 2 1 0
        let got: Vec<u8> = l.iter().map(|x| x.1).collect();
        assert_eq!(got, [0, 0, 0, 1, 2, 2, 1, 0]);
    }

    #[test]
    fn colours_cycle_after_three_levels() {
        let l = levels("fn f() { ((((x)))) }");
        let opens: Vec<u8> = l.iter().filter(|(c, _)| *c == '(').map(|x| x.1).collect();
        assert_eq!(&opens[1..], [1, 2, 0, 1]); // first '(' is f's parameter list
    }

    #[test]
    fn unmatched_brackets_are_flagged() {
        let l = levels("fn f() { ) }");
        assert!(l.iter().any(|&(c, v)| c == ')' && v == UNMATCHED));
        let l = levels("fn f() { (");
        assert!(l.iter().filter(|x| x.1 == UNMATCHED).count() >= 2, "{l:?}");
    }

    #[test]
    fn brackets_in_strings_and_comments_are_ignored() {
        let l = levels("fn f() { let s = \"(\"; } // )");
        assert!(l.iter().all(|x| x.1 != UNMATCHED), "{l:?}");
        assert_eq!(l.len(), 4);
    }
}
