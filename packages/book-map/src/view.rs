use std::time::Instant;

pub const MIN_ZOOM: f64 = 0.02;
pub const MAX_ZOOM: f64 = 8.0;

/// The camera. A point of the desk is on the screen at `x + z * point`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl View {
    pub fn world(self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.x) / self.z, (y - self.y) / self.z)
    }

    pub fn zoom(&mut self, x: f64, y: f64, f: f64) {
        let (u, v) = self.world(x, y);
        self.z = (self.z * f).clamp(MIN_ZOOM, MAX_ZOOM);
        self.x = x - u * self.z;
        self.y = y - v * self.z;
    }

    pub fn centered_on(wx: f64, wy: f64, z: f64, vw: f64, vh: f64) -> Self {
        let z = z.clamp(MIN_ZOOM, MAX_ZOOM);
        Self {
            x: vw / 2.0 - wx * z,
            y: vh / 2.0 - wy * z,
            z,
        }
    }

    pub fn screen(self, r: Rect) -> Rect {
        Rect {
            x: self.x + r.x * self.z,
            y: self.y + r.y * self.z,
            w: r.w * self.z,
            h: r.h * self.z,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(self) -> f64 {
        self.y + self.h
    }
    pub fn contains(self, x: f64, y: f64) -> bool {
        (self.x..=self.right()).contains(&x) && (self.y..=self.bottom()).contains(&y)
    }
    pub fn union(self, o: Self) -> Self {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Self {
            x,
            y,
            w: self.right().max(o.right()) - x,
            h: self.bottom().max(o.bottom()) - y,
        }
    }
    pub fn overlap(self, o: Self) -> Option<Self> {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (w, h) = (
            self.right().min(o.right()) - x,
            self.bottom().min(o.bottom()) - y,
        );
        (w > 0. && h > 0.).then_some(Self { x, y, w, h })
    }
    pub fn grow(self, by: f64) -> Self {
        Self::new(self.x - by, self.y - by, self.w + 2. * by, self.h + 2. * by)
    }
}
impl From<Rect> for gtk::graphene::Rect {
    fn from(r: Rect) -> Self {
        Self::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
    }
}

#[derive(Clone, Copy)]
pub struct CameraAnim {
    pub start: View,
    pub target: View,
    pub started: Instant,
    pub duration: f64,
}

impl CameraAnim {
    pub fn sample(&self, vw: f64, vh: f64) -> (View, bool) {
        let elapsed = self.started.elapsed().as_secs_f64();
        if elapsed >= self.duration {
            return (self.target, true);
        }
        let t = (elapsed / self.duration).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t).powi(3);
        let (sx, sy) = self.start.world(vw / 2.0, vh / 2.0);
        let (tx, ty) = self.target.world(vw / 2.0, vh / 2.0);
        let z = (self.start.z.ln() + (self.target.z.ln() - self.start.z.ln()) * ease).exp();
        let cx = sx + (tx - sx) * ease;
        let cy = sy + (ty - sy) * ease;
        (View::centered_on(cx, cy, z, vw, vh), false)
    }
}
