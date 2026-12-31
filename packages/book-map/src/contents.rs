//! Which page is which, when the pages of a PDF change.

use crate::pdf::Book;
use gtk::glib;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path};

/// The pages of a PDF in their order, each as a hash of what it looks like.
pub type Pages = Vec<String>;
/// The hash of a page without any content starts with this.
const BLANK: &str = "blank-";
/// How many lines of the PDF a reference remembers.
const NEAR: usize = 4;

/// What a PDF file contains now.
#[derive(Clone, Debug, PartialEq)]
pub struct Contents {
    pub pages: Pages,
    /// The name of `pages`. Files with the same pages have the same name.
    pub layout: String,
    /// The bounds of each page in PDF units.
    pub bounds: Vec<[f32; 4]>,
    /// The handwriting in the file itself, by page. A line that is on two pages is left out.
    lines: Vec<Vec<String>>,
    /// The document ID that quaderno-sync gave to the file.
    pub document: Option<String>,
}

/// A page, named by where it was when the reference was made.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PageRef {
    /// The `layout` of the PDF at that time.
    pub at: String,
    pub page: usize,
    /// Lines that the page had. They tell it from pages that look the same.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near: Vec<String>,
}

pub fn hash(data: &[u8]) -> String {
    let hash = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, data).unwrap();
    hash[..32].into()
}
pub fn name(pages: &Pages) -> String {
    hash(pages.join("\n").as_bytes())
}

impl Contents {
    pub fn read(path: &Path) -> Result<Self, String> {
        let book = Book::open(path)?;
        let mut pages = vec![];
        let mut bounds = vec![];
        let mut lines = vec![];
        for page in 0..book.pages {
            let (bytes, blank, size) = book.fingerprint(page)?;
            bounds.push(size);
            // 64 bits are enough to tell the pages of one PDF apart.
            let hex: String = bytes[..8].iter().map(|b| format!("{b:02x}")).collect();
            pages.push(if blank { BLANK.to_string() + &hex } else { hex });
            let found = book.inks(page)?.into_iter();
            lines.push(
                found
                    .map(|line| hash(line.as_bytes())[..8].into())
                    .collect(),
            );
        }
        let document = book.sync_state()?.and_then(|state| {
            let state: serde_json::Value = serde_json::from_str(&state).ok()?;
            Some(state[0][1].as_str()?.to_string())
        });
        Ok(Self::new(pages, bounds, lines, document))
    }
    fn new(
        pages: Pages,
        bounds: Vec<[f32; 4]>,
        mut lines: Vec<Vec<String>>,
        document: Option<String>,
    ) -> Self {
        let mut count = HashMap::<String, usize>::new();
        for line in lines.iter().flatten() {
            *count.entry(line.clone()).or_default() += 1;
        }
        for page in &mut lines {
            page.retain(|line| count[line] == 1);
        }
        Self {
            layout: name(&pages),
            pages,
            bounds,
            lines,
            document,
        }
    }

    pub fn refer(&self, page: usize) -> PageRef {
        let alike = self.pages.iter().filter(|p| **p == self.pages[page]);
        let near = match alike.count() {
            1 => vec![],
            _ => self.lines[page].iter().take(NEAR).cloned().collect(),
        };
        PageRef {
            at: self.layout.clone(),
            page,
            near,
        }
    }

    /// Finds the page of a reference that was made when the PDF had the pages `then`.
    /// Returns None if the page is gone, or if more than one page could be it.
    pub fn find(&self, reference: &PageRef, then: &Pages) -> Option<usize> {
        let (old, new) = (then, &self.pages);
        let i = reference.page;
        let wanted = old.get(i)?;
        let same: Vec<_> = (0..new.len()).filter(|&j| new[j] == *wanted).collect();
        let near = |j: &&usize| self.lines[**j].iter().any(|l| reference.near.contains(l));
        let marked: Vec<_> = same.iter().filter(near).collect();
        match marked[..] {
            [] => {}
            [&page] => return Some(page),
            _ => return None,
        }
        if old == new {
            return Some(i);
        }
        let count = |pages: &Pages, page| pages.iter().filter(|p| *p == page).count();
        if same.len() == 1 && count(old, wanted) == 1 {
            return Some(same[0]);
        }
        // Pages that look alike are told apart by the nearest pages around them that exist once.
        let once = |k: &usize| count(old, &old[*k]) == 1 && count(new, &old[*k]) == 1;
        let place = |k: usize| new.iter().position(|p| *p == old[k]).unwrap();
        let before = (0..i).rev().find(once);
        let after = (i + 1..old.len()).find(once);
        let then = before.map_or(0, |k| k + 1)..after.unwrap_or(old.len());
        let now = before.map_or(0, |k| place(k) + 1)..after.map_or(new.len(), place);
        let then: Vec<_> = then.filter(|&k| old[k] == *wanted).collect();
        let now: Vec<_> = now.filter(|&k| new[k] == *wanted).collect();
        let nth = then.iter().position(|&k| k == i)?;
        (then.len() == now.len()).then(|| now[nth])
    }

    /// Where each page of an older state is now. `near` has the lines that some pages had then.
    ///
    /// Unlike `find`, this may guess: a page that changed its look is followed by its place among
    /// the others. That is good enough for a place on the desk, but not for handwriting.
    pub fn follow(&self, then: &Pages, near: &HashMap<usize, Vec<String>>) -> Vec<Option<usize>> {
        if *then == self.pages && near.is_empty() {
            return (0..then.len()).map(Some).collect();
        }
        let mut to = vec![None; then.len()];
        let mut from = vec![None; self.pages.len()];
        let (marked, others): (Vec<_>, Vec<_>) =
            (0..then.len()).partition(|page| near.contains_key(page));
        for page in marked.into_iter().chain(others) {
            let reference = PageRef {
                at: String::new(),
                page,
                near: near.get(&page).cloned().unwrap_or_default(),
            };
            if let Some(now) = self.find(&reference, then).filter(|&j| from[j].is_none()) {
                (to[page], from[now]) = (Some(now), Some(page));
            }
        }
        // Pages that look alike are still more likely to be each other than to be another page.
        for page in (0..then.len())
            .filter(|&page| to[page].is_none())
            .collect::<Vec<_>>()
        {
            let same = |&now: &usize| from[now].is_none() && self.pages[now] == then[page];
            if let Some(now) = (0..from.len()).find(same) {
                (to[page], from[now]) = (Some(now), Some(page));
            }
        }
        // The old page that comes after the one before.
        let mut next = 0;
        for (now, from) in from.into_iter().enumerate() {
            match from {
                Some(page) => next = page + 1,
                None if to.get(next) == Some(&None) => {
                    to[next] = Some(now);
                    next += 1;
                }
                None => {}
            }
        }
        to
    }

    /// Whether the PDF has a page of `then` that cannot be a page of any other PDF by chance.
    pub fn shares_a_page(&self, then: &Pages) -> bool {
        let mut known = self.pages.iter().filter(|p| !p.starts_with(BLANK));
        known.any(|p| then.contains(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents(pages: &str) -> Contents {
        lined(pages, &[])
    }
    /// One letter for each page. `lines` are the pages that have a line, with its name.
    fn lined(pages: &str, lines: &[(usize, &str)]) -> Contents {
        let pages: Vec<_> = pages.chars().map(String::from).collect();
        let mut on = vec![vec![]; pages.len()];
        for (page, line) in lines {
            on[*page].push(line.to_string());
        }
        let bounds = vec![[0., 0., 612., 792.]; pages.len()];
        Contents::new(pages, bounds, on, None)
    }
    #[test]
    fn a_page_is_found_only_where_it_must_be() {
        // `-` is a page that looks like others.
        for (old, page, new, found) in [
            ("abc", 1, "abc", Some(1)),
            ("abc", 1, "xabc", Some(2)),
            ("abc", 1, "cab", Some(2)),
            ("abc", 1, "axc", None),
            ("abc", 1, "ac", None),
            ("abc", 1, "abcb", Some(1)),
            ("abc", 1, "abbc", None),
            ("a-b-c", 1, "xa-b-c", Some(2)),
            ("a-b-c", 3, "xa-b-c", Some(4)),
            ("a-b-c", 1, "ab-c", None),
            ("a-b-c", 3, "ab-c", Some(2)),
            ("a-b-c", 1, "b-ca-", None),
            ("a--b", 2, "xa--b", Some(3)),
            ("a--b", 2, "a---b", None),
            ("-a", 0, "--a", None),
            ("a-", 1, "a-x", Some(1)),
            ("---", 1, "---", Some(1)),
            ("---", 1, "----", None),
            ("---", 1, "--", None),
            ("abc", 3, "abc", None),
        ] {
            let reference = contents(old).refer(page.min(old.len() - 1));
            let reference = PageRef { page, ..reference };
            let then = contents(old).pages;
            assert_eq!(
                contents(new).find(&reference, &then),
                found,
                "{old} {page} {new}"
            );
        }
    }
    #[test]
    fn a_page_with_another_look_is_followed_by_its_place() {
        for (old, new, to) in [
            ("abc", "abc", [Some(0), Some(1), Some(2)]),
            ("abc", "axc", [Some(0), Some(1), Some(2)]),
            ("abc", "xaybzc", [Some(1), Some(3), Some(5)]),
            ("abc", "cab", [Some(1), Some(2), Some(0)]),
            ("abc", "ac", [Some(0), None, Some(1)]),
            ("abc", "axyc", [Some(0), Some(1), Some(3)]),
            ("abc", "xyz", [Some(0), Some(1), Some(2)]),
            ("abc", "x", [Some(0), None, None]),
            ("---", "----", [Some(0), Some(1), Some(2)]),
        ] {
            let then = contents(old).pages;
            let near = HashMap::new();
            assert_eq!(contents(new).follow(&then, &near), to, "{old} {new}");
        }
        // The line moved to another page, so the two pages changed their places.
        let near = HashMap::from([(1, vec!["x".to_string()])]);
        let now = lined("---", &[(2, "x")]);
        let to = [Some(0), Some(2), Some(1)];
        assert_eq!(now.follow(&contents("---").pages, &near), to);
    }
    #[test]
    fn handwriting_in_the_pdf_tells_equal_pages_apart() {
        let old = lined("---", &[(1, "x"), (1, "y"), (2, "z")]);
        let page = old.refer(1);
        // The page moved, also when every page still looks the same.
        for (new, found) in [
            (lined("---", &[(0, "y"), (1, "z")]), Some(0)),
            (lined("----", &[(3, "x")]), Some(3)),
            // A line that was copied to another page proves nothing.
            (lined("----", &[(0, "x"), (3, "x")]), None),
            (lined("----", &[(0, "x"), (3, "y")]), None),
            (lined("----", &[(0, "new")]), None),
        ] {
            assert_eq!(new.find(&page, &old.pages), found);
        }
    }
}
