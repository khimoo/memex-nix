use crate::map::Map;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, c_char, c_void},
};

#[derive(Clone, Debug, Serialize, Deserialize, Hash, PartialEq, Eq)]
pub struct Id {
    pub page: i32,
    name: String,
    occurrence: usize,
}

pub struct Annotation {
    pub id: Id,
    pub bounds: [f64; 4],
    lines: Vec<Vec<(f64, f64)>>,
}

pub struct Index<'a> {
    pub page: i32,
    pub hidden: &'a HashSet<Id>,
    pub items: Vec<Annotation>,
    pub counts: HashMap<String, usize>,
}

// Called synchronously while book_load owns the mutable index.
pub unsafe extern "C" fn visit(
    state: *mut c_void,
    nm: *const c_char,
    ink: i32,
    x: f32,
    y: f32,
    r: f32,
    b: f32,
) -> i32 {
    let index = unsafe { &mut *state.cast::<Index>() };
    let name = if nm.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(nm) }.to_string_lossy().into_owned()
    };
    let name = if name.is_empty() {
        format!("{ink}:bounds:{x:?},{y:?},{r:?},{b:?}")
    } else {
        format!("{ink}:{name}")
    };
    let count = index.counts.entry(name.clone()).or_default();
    let id = Id {
        page: index.page,
        name,
        occurrence: *count,
    };
    *count += 1;
    if index.hidden.contains(&id) {
        return 0;
    }
    index.items.push(Annotation {
        id,
        bounds: [x as f64, y as f64, r as f64, b as f64],
        lines: vec![],
    });
    1
}
pub unsafe extern "C" fn point(state: *mut c_void, start: i32, x: f32, y: f32) {
    let index = unsafe { &mut *state.cast::<Index>() };
    if let Some(a) = index.items.last_mut() {
        if start != 0 {
            a.lines.push(vec![])
        }
        if let Some(line) = a.lines.last_mut() {
            line.push((x as f64, y as f64))
        }
    }
}

impl Annotation {
    fn distance(&self, x: f64, y: f64, tolerance: f64) -> Option<f64> {
        let [l, t, r, b] = self.bounds;
        if x < l - tolerance || x > r + tolerance || y < t - tolerance || y > b + tolerance {
            return None;
        }
        if self.lines.is_empty() {
            return ((l..=r).contains(&x) && (t..=b).contains(&y)).then_some(0.);
        }
        let mut nearest = f64::INFINITY;
        for line in &self.lines {
            let Some(&(mut a, mut b)) = line.first() else {
                continue;
            };
            for &(c, d) in line {
                let (dx, dy) = (c - a, d - b);
                let f =
                    (((x - a) * dx + (y - b) * dy) / (dx * dx + dy * dy).max(1e-9)).clamp(0., 1.);
                nearest = nearest.min((x - a - f * dx).hypot(y - b - f * dy));
                (a, b) = (c, d);
            }
        }
        (nearest <= tolerance).then_some(nearest)
    }
}
impl Map {
    pub fn annotation_at(&self, x: f64, y: f64) -> Option<Id> {
        let (wx, wy) = self.view.world(x, y);
        let page = self.page_at_world(wx, wy)?;
        let (px, py, _, _) = self.page_rect(page);
        self.pdf
            .annotations
            .get(&page)?
            .iter()
            .rev()
            .filter_map(|a| {
                a.distance(wx - px, wy - py, (6. / self.view.z).max(2.))
                    .map(|d| (a, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(a, _)| a.id.clone())
    }

    pub fn outline(&self, c: &gtk::cairo::Context, id: &Id) {
        let Some(a) = self
            .pdf
            .annotations
            .get(&id.page)
            .and_then(|items| items.iter().find(|a| a.id == *id))
        else {
            return;
        };
        let (px, py, _, _) = self.page_rect(id.page);
        let [l, t, r, b] = a.bounds;
        let v = self.view;
        let _ = c.save();
        c.rectangle(
            v.x + (px + l) * v.z - 3.,
            v.y + (py + t) * v.z - 3.,
            (r - l) * v.z + 6.,
            (b - t) * v.z + 6.,
        );
        c.set_source_rgba(0.16, 0.52, 0.95, 0.14);
        let _ = c.fill_preserve();
        c.set_source_rgb(0.16, 0.52, 0.95);
        c.set_line_width(1.5);
        let _ = c.stroke();
        let _ = c.restore();
    }
}
