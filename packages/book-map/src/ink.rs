use crate::{
    pages::{PAGE_H, PAGE_W},
    view::Rect,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

/// A line. On a PDF its coordinates start at the corner of the page, which is `PAGE_W` wide.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Saved", into = "Saved")]
pub struct Stroke {
    pub pdf: Option<PdfTarget>,
    pub points: Vec<(f64, f64, f64)>,
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

/// What makes a stroke a line of the PDF pen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PdfTarget {
    pub id: String,
    /// The page in PDF units.
    pub bounds: [f32; 4],
}
impl PdfTarget {
    pub fn new(bounds: [f32; 4]) -> Self {
        Self {
            id: gtk::glib::uuid_string_random().to_string(),
            bounds,
        }
    }
    /// Where the page is in the coordinates of the stroke, and how large.
    pub fn frame(&self) -> (f64, f64, f64) {
        let [x0, y0, x1, y1] = self.bounds.map(f64::from);
        let scale = (PAGE_W / (x1 - x0)).min(PAGE_H / (y1 - y0));
        let left = (PAGE_W - (x1 - x0) * scale) / 2.;
        (left, (PAGE_H - (y1 - y0) * scale) / 2., scale)
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        let (left, top, _) = self.frame();
        (left..=PAGE_W - left).contains(&x) && (top..=PAGE_H - top).contains(&y)
    }
}
impl Stroke {
    pub fn new(pdf: Option<PdfTarget>) -> Self {
        Self {
            pdf,
            points: Vec::new(),
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    pub fn push(&mut self, x: f64, y: f64, p: f64) {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
        self.points.push((x, y, p));
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(
            self.min_x,
            self.min_y,
            self.max_x - self.min_x,
            self.max_y - self.min_y,
        )
        .grow(4.)
    }

    /// Draws the stroke in its own coordinates. `z` is the scale of `c` on the screen.
    pub fn draw(&self, c: &gtk::cairo::Context, z: f64) {
        c.set_line_cap(gtk::cairo::LineCap::Round);
        if self.pdf.is_some() {
            c.set_source_rgb(1., 0.247059, 0.247059)
        } else {
            c.set_source_rgb(0.94, 0.2, 0.09)
        }
        let Some(&(mut x0, mut y0, _)) = self.points.first() else {
            return;
        };
        let scale = self.pdf.as_ref().map(|t| t.frame().2);
        for &(x, y, p) in &self.points {
            let width = scale.map_or(0.6 + 3.4 * p, |s| 2. * s);
            c.set_line_width(width.max(1. / z));
            c.move_to(x0, y0);
            c.line_to(x, y);
            let _ = c.stroke();
            (x0, y0) = (x, y);
        }
    }
}

/// The points of a stroke as one string of `x,y,pressure`.
/// Every point as JSON numbers would take five lines.
fn write(stroke: &Stroke) -> String {
    let mut text = String::new();
    for (x, y, p) in &stroke.points {
        let gap = if text.is_empty() { "" } else { " " };
        write!(text, "{gap}{x:.2},{y:.2},{p:.3}").unwrap();
    }
    text
}
fn read(text: &str) -> Result<Stroke, &'static str> {
    let mut stroke = Stroke::new(None);
    for point in text.split(' ') {
        let mut n = point.split(',').map(|n| n.parse::<f64>().ok());
        match (n.next(), n.next(), n.next(), n.next()) {
            (Some(Some(x)), Some(Some(y)), Some(Some(p)), None)
                if x.is_finite() && y.is_finite() && (0. ..=1.).contains(&p) =>
            {
                stroke.push(x, y, p)
            }
            _ => return Err("手書きの形式が不正です"),
        }
    }
    Ok(stroke)
}
/// A stroke in the notebook of a PDF.
#[derive(Serialize, Deserialize)]
struct Saved {
    points: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pdf: Option<PdfTarget>,
}
impl From<Stroke> for Saved {
    fn from(stroke: Stroke) -> Self {
        Self {
            points: write(&stroke),
            pdf: stroke.pdf,
        }
    }
}
impl TryFrom<Saved> for Stroke {
    type Error = &'static str;
    fn try_from(saved: Saved) -> Result<Self, Self::Error> {
        let stroke = read(&saved.points)?;
        Ok(Self {
            pdf: saved.pdf,
            ..stroke
        })
    }
}

/// Ink in a desk file: only the points of each stroke.
pub mod compact {
    use super::{Stroke, read, write};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(ink: &[Stroke], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(ink.iter().map(write))
    }
    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<Vec<Stroke>, D::Error> {
        let ink = Vec::<String>::deserialize(d)?;
        let ink = ink.iter().map(|text| read(text).map_err(D::Error::custom));
        ink.collect()
    }
}
