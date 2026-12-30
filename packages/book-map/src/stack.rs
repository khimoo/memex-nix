//! A stack of PDF pages. A page that lies alone is a stack of one page.

use crate::{contents::PageRef, place::Source};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, rc::Rc};

/// A page of a PDF on the desk. Each page is there only once.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub source: Rc<Source>,
    pub page: PageRef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Saved", into = "Saved")]
pub struct Stack {
    /// Never empty. Turning the stack does not change this order.
    sheets: Vec<Sheet>,
    /// The sheet in front. The ones behind it follow in their order, and then the first ones.
    top: usize,
}

impl Stack {
    /// `top` is the place of the front sheet. Returns None without any sheets.
    pub fn new(sheets: Vec<Sheet>, top: usize) -> Option<Self> {
        let last = sheets.len().checked_sub(1)?;
        let top = top.min(last);
        Some(Self { sheets, top })
    }
    pub fn sheets(&self) -> &[Sheet] {
        &self.sheets
    }
    pub fn top(&self) -> usize {
        self.top
    }
    pub fn front(&self) -> &Sheet {
        &self.sheets[self.top]
    }
    /// The place of the sheet that lies this deep under the front.
    pub fn below(&self, depth: i32) -> usize {
        (self.top as i32 + depth).rem_euclid(self.sheets.len() as i32) as usize
    }
    pub fn turn_to(&mut self, place: usize) {
        self.top = place.min(self.sheets.len() - 1);
    }

    /// Takes the front sheet off, unless it is the only one.
    pub fn lift(&mut self) -> Option<Self> {
        if self.sheets.len() == 1 {
            return None;
        }
        let sheet = self.sheets.remove(self.top);
        self.top %= self.sheets.len();
        Some(Self {
            sheets: vec![sheet],
            top: 0,
        })
    }
    /// Puts another stack on top of this one.
    pub fn put(&mut self, other: Self) {
        let last = self.sheets.last().unwrap();
        let next = PageRef {
            page: last.page.page + 1,
            near: other.sheets[0].page.near.clone(),
            at: last.page.at.clone(),
        };
        let follows = other.sheets[0].page == next && other.sheets[0].source == last.source;
        // In front of the first sheet is also behind the last one. The last page goes back there.
        let at = match self.top {
            0 if follows => self.sheets.len(),
            top => top,
        };
        self.sheets.splice(at..at, other.sheets);
        self.top = at + other.top;
    }

    /// Keeps only the sheets that `keep` accepts. Returns None if none is left.
    pub fn retain(mut self, mut keep: impl FnMut(&Sheet) -> bool) -> Option<Self> {
        let kept: Vec<_> = self.sheets.iter().map(&mut keep).collect();
        let top = kept[..self.top].iter().filter(|kept| **kept).count();
        let mut kept = kept.into_iter();
        self.sheets.retain(|_| kept.next().unwrap());
        let top = if top < self.sheets.len() { top } else { 0 };
        Self::new(self.sheets, top)
    }
    /// Brings the pages of one PDF to its current state.
    pub fn renew(&mut self, of: impl Fn(&Source) -> bool, change: &Change) {
        let now = |sheet: &Sheet| of(&sheet.source) && sheet.page.at == change.at;
        let old: Vec<_> = self.sheets.iter().filter(|s| of(&s.source)).collect();
        if old.is_empty() {
            return;
        }
        let in_order = old.is_sorted_by_key(|s| s.page.page);

        let mut lost = vec![false; self.sheets.len()];
        for (sheet, lost) in self.sheets.iter_mut().zip(&mut lost) {
            if of(&sheet.source) {
                match (change.to)(&sheet.page) {
                    Some(page) => sheet.page = change.pages[page].clone(),
                    None => *lost = true,
                }
            }
        }
        // A page that is gone leaves the stack. A stack without any other page stays, so that
        // it still has its place on the desk if the page comes back.
        if lost.contains(&false) {
            let mut lost = lost.iter();
            let stack = self.clone().retain(|_| !lost.next().unwrap());
            *self = stack.unwrap();
        }
        let front = self.front().clone();

        // A new page comes after the one before it, wherever that is.
        let leading = (0..).zip(&change.new).take_while(|(i, page)| i == *page);
        let leading = leading.count();
        let (first, rest) = change.new.split_at(leading);
        let first = first.iter().rev().map(|&page| (page, page + 1, 0));
        for (page, beside, after) in first.chain(rest.iter().map(|&page| (page, page - 1, 1))) {
            let beside = |s: &Sheet| now(s) && s.page.page == beside;
            if let Some(i) = self.sheets.iter().position(beside) {
                let sheet = Sheet {
                    source: self.sheets[i].source.clone(),
                    page: change.pages[page].clone(),
                };
                self.sheets.insert(i + after, sheet);
            }
        }
        // A stack that was in the order of the PDF follows a new order of its pages.
        if in_order {
            let places: Vec<_> = (0..self.sheets.len())
                .filter(|&i| now(&self.sheets[i]))
                .collect();
            let mut sheets: Vec<_> = places.iter().map(|&i| self.sheets[i].clone()).collect();
            sheets.sort_by_key(|s| s.page.page);
            for (i, sheet) in places.into_iter().zip(sheets) {
                self.sheets[i] = sheet;
            }
        }
        let same = |s: &Sheet| {
            let (a, b) = (&s.page, &front.page);
            s.source == front.source && (&a.at, a.page) == (&b.at, b.page)
        };
        self.top = self.sheets.iter().position(same).unwrap();
    }
}

/// How the pages of a PDF changed.
pub struct Change<'a> {
    /// The current state of the PDF, and its pages.
    pub at: &'a str,
    pub pages: Vec<PageRef>,
    /// Where a page is now. None if the PDF does not have it any more.
    pub to: Box<dyn Fn(&PageRef) -> Option<usize> + 'a>,
    /// The pages that the PDF did not have before, in their order.
    pub new: Vec<usize>,
}

/// Pages of one PDF that follow each other in a stack.
#[derive(Serialize, Deserialize)]
struct Run {
    source: Source,
    at: String,
    /// Counted from 0. `last` is in the run, too.
    first: usize,
    last: usize,
    /// Pairs, since serde cannot read numbers as keys inside a card.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    near: Vec<(usize, Vec<String>)>,
}
#[derive(Serialize, Deserialize)]
struct Saved {
    stack: Vec<Run>,
    top: usize,
}
impl From<Stack> for Saved {
    fn from(stack: Stack) -> Self {
        let mut runs: Vec<Run> = vec![];
        for Sheet { source, page } in stack.sheets {
            let next =
                |r: &&mut Run| r.last + 1 == page.page && r.at == page.at && r.source == *source;
            let run = match runs.last_mut().filter(next) {
                Some(run) => run,
                None => {
                    runs.push(Run {
                        source: (*source).clone(),
                        at: page.at,
                        first: page.page,
                        last: page.page,
                        near: vec![],
                    });
                    runs.last_mut().unwrap()
                }
            };
            run.last = page.page;
            if !page.near.is_empty() {
                run.near.push((page.page, page.near));
            }
        }
        Self {
            stack: runs,
            top: stack.top,
        }
    }
}
impl TryFrom<Saved> for Stack {
    type Error = &'static str;
    fn try_from(saved: Saved) -> Result<Self, Self::Error> {
        let mut sheets = vec![];
        for run in saved.stack {
            // A damaged number must not fill the memory.
            if run.last.checked_sub(run.first).is_none_or(|n| n > 100_000) {
                return Err("the pages of a stack are out of order");
            }
            let source = Rc::new(run.source);
            let mut near: HashMap<_, _> = run.near.into_iter().collect();
            sheets.extend((run.first..=run.last).map(|page| Sheet {
                source: source.clone(),
                page: PageRef {
                    at: run.at.clone(),
                    page,
                    near: near.remove(&page).unwrap_or_default(),
                },
            }));
        }
        Self::new(sheets, saved.top).ok_or("a stack has no pages")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str) -> Rc<Source> {
        let json = serde_json::json!({ "base": "root", "id": null, "relative": name });
        Rc::new(serde_json::from_value(json).unwrap())
    }
    fn page(at: &str, page: usize) -> PageRef {
        let (at, near) = (at.into(), vec![]);
        PageRef { at, page, near }
    }
    /// `a3 b0` is page 3 of `a.pdf` in front of page 0 of `b.pdf`. `*` marks the front sheet.
    fn stack(text: &str) -> Stack {
        let top = text.split(' ').position(|s| s.ends_with('*'));
        let sheets = text.split(' ').map(|s| {
            let (name, number) = s.trim_end_matches('*').split_at(1);
            Sheet {
                source: source(name),
                page: page("old", number.parse().unwrap()),
            }
        });
        Stack::new(sheets.collect(), top.unwrap()).unwrap()
    }
    fn show(stack: &Stack) -> String {
        let sheet = |(i, s): (usize, &Sheet)| {
            let front = if i == stack.top { "*" } else { "" };
            format!("{}{}{front}", s.source.relative.display(), s.page.page)
        };
        let sheets: Vec<_> = stack.sheets.iter().enumerate().map(sheet).collect();
        sheets.join(" ")
    }

    #[test]
    fn a_page_goes_back_to_its_place_until_the_stack_turns() {
        for (before, lifted, rest) in [
            ("a0 a1* a2", "a1*", "a0 a2*"),
            ("a0 a1 a2*", "a2*", "a0* a1"),
            ("a0* a1", "a0*", "a1*"),
        ] {
            let mut s = stack(before);
            let page = s.lift().unwrap();
            assert_eq!((show(&page).as_str(), show(&s).as_str()), (lifted, rest));
            s.put(page);
            assert_eq!(show(&s), before);
        }
        assert_eq!(stack("a0*").lift(), None);
    }
    #[test]
    fn a_stack_goes_on_top_of_another_one() {
        let mut s = stack("a0 a1* a2");
        s.put(stack("b0 b1* b2"));
        assert_eq!(show(&s), "a0 b0 b1* b2 a1 a2");
    }
    #[test]
    fn stacks_follow_the_pages_of_a_pdf() {
        // The new PDF is written as the old number of each page. `+` is a new page.
        for (before, pdf, after) in [
            ("a0 a1* a2", "0 1 2", "a0 a1* a2"),
            ("a0 a1* a2", "+ 0 1 + 2", "a0 a1 a2* a3 a4"),
            ("a0 a1* a2", "+ + 0 1 2 +", "a0 a1 a2 a3* a4 a5"),
            // The new page follows page 1 to the stack that has it.
            ("a0 a2*", "0 1 + 2", "a0 a3*"),
            ("b7 a1* b8", "0 1 + 2", "b7 a1* a2 b8"),
            // A page that is gone.
            ("a0 a1* a2", "0 2", "a0 a1*"),
            ("a0 a1 a2*", "0 1", "a0* a1"),
            ("a1* b0", "0 2", "b0*"),
            ("a1*", "0 2", "a1*"),
            // A new order, for a stack that was in order and for one that was not.
            ("a0 b3 a1* a2", "2 0 1", "a0 b3 a1 a2*"),
            ("a1 a0*", "1 0", "a0 a1*"),
        ] {
            let pdf: Vec<_> = pdf.split(' ').map(|p| p.parse::<usize>().ok()).collect();
            let change = Change {
                at: "new",
                pages: (0..pdf.len()).map(|p| page("new", p)).collect(),
                to: Box::new(|old| pdf.iter().position(|p| *p == Some(old.page))),
                new: (0..pdf.len()).filter(|&p| pdf[p].is_none()).collect(),
            };
            let mut s = stack(before);
            s.renew(|s| s.relative.as_os_str() == "a", &change);
            assert_eq!(show(&s), after, "{before} {pdf:?}");
        }
    }
    #[test]
    fn a_stack_is_saved_as_runs_of_pages() {
        let mut s = stack("a3 a4 a5* b6 a7 a9 a8");
        s.sheets[1].page.near = vec!["x".into()];
        let saved = serde_json::to_value(&s).unwrap();
        let runs = saved["stack"].as_array().unwrap();
        let ends: Vec<_> = runs.iter().map(|r| (&r["first"], &r["last"])).collect();
        let number = |n: i32| serde_json::Value::from(n);
        let expected = [(3, 5), (6, 6), (7, 7), (9, 9), (8, 8)];
        let expected = expected.map(|(a, b)| (number(a), number(b)));
        assert_eq!(ends, expected.each_ref().map(|(a, b)| (a, b)));
        assert_eq!(serde_json::from_value::<Stack>(saved).unwrap(), s);

        for (first, last, ok) in [(0, 0, true), (1, 0, false), (0, 1_u64 << 60, false)] {
            let run = serde_json::json!(
                { "source": *source("a"), "at": "", "first": first, "last": last }
            );
            let saved = serde_json::json!({ "stack": [run], "top": 9 });
            assert_eq!(serde_json::from_value::<Stack>(saved).is_ok(), ok);
        }
        let empty = serde_json::json!({ "stack": [], "top": 0 });
        assert!(serde_json::from_value::<Stack>(empty).is_err());
    }
}
