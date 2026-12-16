//! Which enclosing scopes to show for sticky scroll and breadcrumbs. Pure
//! functions over fold regions (indentation-based scopes).

use crate::fold::FoldRange;

/// Most scope lines sticky scroll pins at once.
pub const MAX_STICKY: usize = 3;

/// Header lines of the scopes that should stay pinned when `top_line` is the
/// first line in the viewport, outermost first. A pinned header covers a row,
/// so what is *under* the overlay is checked until the count settles.
pub fn sticky_chain(ranges: &[FoldRange], top_line: usize, max: usize) -> Vec<usize> {
    let chain_at = |probe: usize| -> Vec<usize> {
        let mut starts: Vec<usize> = ranges.iter().filter(|r| r.start < probe && probe <= r.end).map(|r| r.start).collect();
        starts.sort_unstable();
        starts.dedup();
        if starts.len() > max {
            starts.drain(..starts.len() - max);
        }
        starts
    };
    let mut n = 0;
    let mut chain = chain_at(top_line);
    while chain.len() > n {
        n = chain.len();
        let next = chain_at(top_line + n);
        if next.len() <= n {
            break;
        }
        chain = next;
    }
    chain
}

/// Header lines of the scopes holding `line` (a scope's own header counts as
/// inside it), outermost first.
pub fn scope_chain(ranges: &[FoldRange], line: usize) -> Vec<usize> {
    let mut starts: Vec<usize> = ranges.iter().filter(|r| r.start <= line && line <= r.end).map(|r| r.start).collect();
    starts.sort_unstable();
    starts.dedup();
    starts
}

/// A short label for a scope header line: `pub fn add(&mut self) {` -> `pub fn add(&mut self)`.
pub fn header_label(text: &str) -> String {
    let t = text.trim().trim_end_matches(['{', ':', ' ', '\t']).trim_end();
    let t = if t.is_empty() { text.trim() } else { t };
    let mut out: String = t.chars().take(40).collect();
    if t.chars().count() > 40 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: usize, e: usize) -> FoldRange {
        FoldRange { start: s, end: e }
    }

    #[test]
    fn nothing_sticks_at_the_top() {
        assert!(sticky_chain(&[r(0, 10)], 0, 3).is_empty());
    }

    #[test]
    fn enclosing_scopes_stick_outermost_first() {
        let ranges = [r(0, 30), r(2, 20), r(5, 8), r(22, 28)];
        // viewport starts at line 6: inside 0..30, 2..20 and 5..8
        assert_eq!(sticky_chain(&ranges, 6, 3), [0, 2, 5]);
        // past the inner scope's end it no longer sticks
        assert_eq!(sticky_chain(&ranges, 10, 3), [0, 2]);
        assert_eq!(sticky_chain(&ranges, 25, 3), [0, 22]);
    }

    #[test]
    fn the_innermost_scopes_win_when_there_are_too_many() {
        let ranges = [r(0, 50), r(1, 49), r(2, 48), r(3, 47), r(4, 46)];
        assert_eq!(sticky_chain(&ranges, 20, 3).len(), 3);
        assert_eq!(*sticky_chain(&ranges, 20, 3).last().unwrap(), 4);
    }

    #[test]
    fn a_scope_whose_header_reaches_the_top_pins_too() {
        // header at the first visible line: the pinned row would cover it
        let ranges = [r(0, 30), r(6, 12)];
        assert_eq!(sticky_chain(&ranges, 6, 3), [0, 6]);
    }

    #[test]
    fn scope_chain_includes_own_header() {
        let ranges = [r(0, 30), r(2, 20)];
        assert_eq!(scope_chain(&ranges, 2), [0, 2]);
        assert_eq!(scope_chain(&ranges, 25), [0]);
        assert!(scope_chain(&ranges, 40).is_empty());
    }

    #[test]
    fn labels_drop_brackets_and_cut_long_headers() {
        assert_eq!(header_label("    pub fn add(&mut self) {"), "pub fn add(&mut self)");
        assert_eq!(header_label("def run():"), "def run()");
        assert_eq!(header_label("{"), "{");
        assert!(header_label(&"x".repeat(80)).ends_with('…'));
    }
}
