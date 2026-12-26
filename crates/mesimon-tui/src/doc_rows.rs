//! A long document's rows as runs laid end to end (T-2092). A crown's
//! conversation is tens of thousands of rows of which a frame shows fifty:
//! a run is shared, never copied, so a document that differs from the last
//! one by a message or by the hand open in it costs that message, and only
//! the rows the window shows are cloned.

use ratatui::style::Modifier;
use ratatui::text::Line;
use std::ops::Range;
use std::rc::Rc;

/// The rows a window is cut from: a document's runs, or a short one's list.
pub(crate) trait DocRows {
    fn len(&self) -> usize;
    /// Row `i` as it was laid out, for what it says.
    fn line(&self, i: usize) -> &Line<'static>;
    /// The rows of `range`, as they are drawn.
    fn part(&self, range: Range<usize>) -> Vec<Line<'static>>;
}

impl DocRows for Vec<Line<'static>> {
    fn len(&self) -> usize {
        Vec::len(self)
    }
    fn line(&self, i: usize) -> &Line<'static> {
        &self[i]
    }
    fn part(&self, range: Range<usize>) -> Vec<Line<'static>> {
        self[range].to_vec()
    }
}

impl<T: DocRows> DocRows for Rc<T> {
    fn len(&self) -> usize {
        T::len(self)
    }
    fn line(&self, i: usize) -> &Line<'static> {
        T::line(self, i)
    }
    fn part(&self, range: Range<usize>) -> Vec<Line<'static>> {
        T::part(self, range)
    }
}

#[derive(Clone)]
struct Run {
    /// Its first row's place in the document.
    start: usize,
    rows: Rc<Vec<Line<'static>>>,
    /// Which of `rows` it is.
    of: Range<usize>,
    /// Drawn dimmed: the conversation around the hand the person is on.
    dim: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Rows {
    runs: Vec<Run>,
    len: usize,
}

impl From<Rc<Vec<Line<'static>>>> for Rows {
    fn from(rows: Rc<Vec<Line<'static>>>) -> Self {
        let mut out = Rows::default();
        out.push(rows);
        out
    }
}

impl From<Vec<Line<'static>>> for Rows {
    fn from(rows: Vec<Line<'static>>) -> Self {
        Rc::new(rows).into()
    }
}

impl Rows {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn push(&mut self, rows: Rc<Vec<Line<'static>>>) {
        let of = 0..rows.len();
        self.push_run(Run { start: 0, rows, of, dim: false });
    }

    fn push_run(&mut self, run: Run) {
        if !run.of.is_empty() {
            let start = self.len;
            self.len += run.of.len();
            self.runs.push(Run { start, ..run });
        }
    }

    /// The last row goes.
    pub(crate) fn pop(&mut self) {
        let Some(last) = self.runs.last_mut() else { return };
        last.of.end -= 1;
        self.len -= 1;
        if last.of.is_empty() {
            self.runs.pop();
        }
    }

    /// Every run but those in `focus` is drawn dimmed.
    pub(crate) fn dim_outside(&mut self, focus: &Range<usize>) {
        for run in &mut self.runs {
            run.dim = !focus.contains(&run.start);
        }
    }

    /// The document with `lines` in the place of the rows of `cut`.
    pub(crate) fn spliced(&self, cut: Range<usize>, lines: Vec<Line<'static>>) -> Rows {
        let mut out = Rows { runs: Vec::with_capacity(self.runs.len() + 3), len: 0 };
        self.runs_in(0..cut.start).for_each(|run| out.push_run(run));
        out.push(Rc::new(lines));
        self.runs_in(cut.end..self.len).for_each(|run| out.push_run(run));
        out
    }

    /// The first `n` rows.
    pub(crate) fn first(&self, n: usize) -> Rows {
        let mut out = Rows::default();
        self.runs_in(0..n).for_each(|run| out.push_run(run));
        out
    }

    /// The run row `i` is in.
    fn at(&self, i: usize) -> usize {
        self.runs.partition_point(|run| run.start <= i).saturating_sub(1)
    }

    /// The runs of `range`, the first and the last cut to it.
    fn runs_in(&self, range: Range<usize>) -> impl Iterator<Item = Run> + '_ {
        assert!(range.end <= self.len, "{range:?} of {} rows", self.len);
        let from = if range.is_empty() { self.runs.len() } else { self.at(range.start) };
        self.runs[from..].iter().take_while(move |run| run.start < range.end).map(move |run| {
            let skip = range.start.saturating_sub(run.start);
            let take = (range.end - run.start).min(run.of.len());
            Run { of: run.of.start + skip..run.of.start + take, ..run.clone() }
        })
    }

    /// The rows of `range` as they were laid out.
    pub(crate) fn lines(
        &self,
        range: Range<usize>,
    ) -> impl DoubleEndedIterator<Item = &Line<'static>> + ExactSizeIterator {
        range.map(|i| self.line(i))
    }
}

impl DocRows for Rows {
    fn len(&self) -> usize {
        self.len
    }

    fn line(&self, i: usize) -> &Line<'static> {
        let run = &self.runs[self.at(i)];
        &run.rows[run.of.clone()][i - run.start]
    }

    fn part(&self, range: Range<usize>) -> Vec<Line<'static>> {
        let mut out = Vec::with_capacity(range.len());
        for run in self.runs_in(range) {
            let from = out.len();
            out.extend_from_slice(&run.rows[run.of]);
            if run.dim {
                for span in out[from..].iter_mut().flat_map(|line| &mut line.spans) {
                    span.style = span.style.add_modifier(Modifier::DIM);
                }
            }
        }
        out
    }
}

impl std::ops::Index<usize> for Rows {
    type Output = Line<'static>;
    fn index(&self, i: usize) -> &Line<'static> {
        self.line(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(names: Range<usize>) -> Vec<Line<'static>> {
        names.map(|n| Line::raw(n.to_string())).collect()
    }

    /// Runs read, cut and spliced as one list of the same rows is, at every
    /// place, dimmed runs keeping their ink through a splice.
    #[test]
    fn runs_read_as_the_one_list_they_stand_for() {
        let mut rows = Rows::default();
        let mut list = Vec::new();
        for n in [3, 0, 1, 4, 2] {
            let run = named(list.len()..list.len() + n);
            list.extend(run.clone());
            rows.push(Rc::new(run));
        }
        assert_eq!(rows.len(), 10);
        for from in 0..=10 {
            assert_eq!(rows.first(from).part(0..from), list[..from]);
            for to in from..=10 {
                assert_eq!(rows.part(from..to), list[from..to]);
                assert!(rows.lines(from..to).eq(&list[from..to]));
                for put in [0, 1, 5] {
                    let mut cut = list.clone();
                    cut.splice(from..to, named(90..90 + put));
                    let spliced = rows.spliced(from..to, named(90..90 + put));
                    assert_eq!(spliced.part(0..cut.len()), cut, "{from}..{to} for {put}");
                    assert_eq!(spliced.len(), cut.len());
                }
            }
        }
        rows.pop();
        assert_eq!(rows.part(0..9), list[..9]);
        // The second run of rows is the focus; what is spliced into it is
        // as given, and what is around it stays dim.
        rows.dim_outside(&(3..4));
        let dim = |rows: &Rows| -> Vec<bool> {
            let is = |l: &Line| l.spans[0].style.add_modifier.contains(Modifier::DIM);
            rows.part(0..rows.len()).iter().map(is).collect()
        };
        let [d, o] = [true, false];
        assert_eq!(dim(&rows), [d, d, d, o, d, d, d, d, d]);
        assert_eq!(dim(&rows.spliced(3..4, named(0..2))), [d, d, d, o, o, d, d, d, d, d]);
        assert_eq!(dim(&rows.spliced(5..6, named(0..1))), [d, d, d, o, d, o, d, d, d]);
    }
}
