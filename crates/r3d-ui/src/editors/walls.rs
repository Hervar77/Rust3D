//! How thick things are, in the 3D view: walls below a limit in colour, and a ruler through the wall under the pointer.
use super::measure::{Ruler, TOOL, activate, draw, length, rulers, store};
use super::{overlays, view3d};
use crate::cx::Cx;
use crate::i18n::{tr, trf};
use crate::modal::Modal;
use crate::pick::{Sight, Vp};
use crate::props::{Num, labelled};
use crate::tool::State;
use egui::{Color32, Key, Pos2, Ui};
use glam::{Mat4, Vec3};
use r3d_eval::{EvalScene, Instance};
use r3d_geom::TriMesh;
use r3d_geom::wall::{Body, Spot};
use r3d_render::view::{Overlay, View, rgba};
use std::sync::Arc;

pub fn register() {
	view3d::register_marks(marks);
	view3d::register_front(front);
}

/// Sides that meet at more than this are the edge of a block and no wall.
const CORNER: f32 = 40.0;
fn body(m: &TriMesh, w: Mat4) -> Body {
	// a skinned mesh keeps its source at rest
	let mut src = m.src.clone();
	src.positions = (*m.positions).clone();
	Body::new(&src, w)
}

type Patches = Vec<([Vec3; 3], Option<f32>)>;
#[derive(Default)]
struct Kept {
	key: Vec<usize>,
	made: Arc<Patches>,
	/// being worked out in the background
	next: Vec<usize>,
}
static KEPT: parking_lot::Mutex<Option<Kept>> = parking_lot::Mutex::new(None);
/// Pieces the surface is cut into for showing, and how many triangles are measured at once instead of on the side.
const PIECES: usize = 40_000;
const QUICK: usize = 20_000;
/// More would be slow to draw and too small to see.
const SHOWN: usize = 400_000;

/// What the pieces of the chosen things measure; nothing while it is being worked out.
fn patches(cx: &Cx, s: &EvalScene) -> Option<Arc<Patches>> {
	let edit = view3d::context(cx) == "edit";
	let chosen = |i: &&Instance| {
		let on = |o| cx.s.doc.objects.get(o).is_some_and(|x| x.selected);
		i.volume.is_none() && i.mesh.of.is_none() && if edit { cx.s.doc.active() == Some(i.object) } else { on(i.object) || on(i.root) }
	};
	let l: Vec<(Arc<TriMesh>, Mat4)> = s.instances.iter().filter(chosen).map(|i| (i.mesh.clone(), i.matrix)).collect();
	let mut key: Vec<usize> = Vec::new();
	for (m, w) in &l {
		key.push(m.key as usize);
		key.extend(w.to_cols_array().iter().map(|x| x.to_bits() as usize));
	}
	let mut g = KEPT.lock();
	let k = g.get_or_insert_default();
	if k.key == key {
		return Some(k.made.clone());
	}
	let all: usize = l.iter().map(|m| m.0.indices.len()).sum();
	let work = move || l.iter().flat_map(|(m, w)| body(m, *w).patches(PIECES * m.indices.len() / all.max(1), CORNER.to_radians())).collect::<Patches>();
	if all <= QUICK {
		*k = Kept { key, made: Arc::new(work()), next: Vec::new() };
		return Some(k.made.clone());
	}
	// one at a time: the next look starts the next one
	if k.next.is_empty() {
		k.next = key.clone();
		let ctx = cx.ctx.clone();
		std::thread::spawn(move || {
			let made = Arc::new(work());
			*KEPT.lock() = Some(Kept { key, made, next: Vec::new() });
			ctx.request_repaint();
		});
	}
	None
}
/// The limit in scene units; without one a millimetre.
fn limit(cx: &Cx, k: &overlays::Show) -> f32 {
	if k.wall_limit > 0.0 { k.wall_limit } else { (0.001 / cx.s.doc.active_scene().unit_scale.max(1e-9)) as f32 }
}
fn marks(cx: &Cx, s: &EvalScene, _: &Vp, o: &mut Overlay) {
	if !cx.show.walls {
		return;
	}
	let most = limit(cx, &cx.show);
	let Some(l) = patches(cx, s) else { return };
	for (t, d) in l.iter().filter_map(|p| Some((p.0, p.1.filter(|d| *d < most * (1.0 - 1e-4))?))).take(SHOWN) {
		// red where nearly nothing is left, yellow at the limit
		o.tri(t, rgba(235, 40 + (170.0 * d / most) as u8, 30, 190));
	}
}
fn front(cx: &mut Cx, ui: &mut Ui, _: &egui::Response, vp: &Vp, s: &EvalScene) {
	if !cx.show.walls {
		return;
	}
	let Some(l) = patches(cx, s) else {
		cx.hint = tr("Measuring the walls…").into();
		return;
	};
	let least = l.iter().filter_map(|p| Some((p.1?, p.0))).min_by(|a, b| a.0.total_cmp(&b.0));
	if let Some((d, t)) = least
		&& let Some(q) = vp.at((t[0] + t[1] + t[2]) / 3.0).filter(|q| vp.rect.contains(*q))
	{
		let c = if d < limit(cx, &cx.show) * (1.0 - 1e-4) { Color32::from_rgb(255, 190, 90) } else { Color32::from_rgb(150, 230, 150) };
		overlays::write(&ui.painter_at(vp.rect), q, &trf("thinnest: {}", &[&length(cx, d as f64)]), 12.0, c);
	}
}
/// The lines of the overlay menu.
pub fn menu(cx: &Cx, ui: &mut Ui, k: &mut overlays::Show) {
	crate::widgets::check(ui, &mut k.walls, tr("Wall Thickness")).on_hover_text(tr("Colour what is thinner than the limit; the thinnest place is written on it"));
	if k.walls {
		let mut x = limit(cx, k) as f64;
		if labelled(ui, tr("Thinnest Allowed"), |ui, w| Num { min: Some(0.0), ..Default::default() }.show(ui, &mut x, w)).0.changed() {
			k.wall_limit = x as f32;
		}
	}
}

/// A ruler through the wall under the pointer, as long as the button is held.
pub(super) struct Through {
	all: Vec<Ruler>,
	sight: Sight,
	/// bodies met so far, by the number the picture has for them
	bodies: rustc_hash::FxHashMap<u32, Vec<Body>>,
	at: Option<Pos2>,
	now: Option<Spot>,
}
impl Through {
	pub(super) fn new(cx: &mut Cx, vp: &Vp, v: Option<&View>, at: Pos2) -> Option<Through> {
		let mut t = Through { all: rulers(cx), sight: Sight::new(&cx.draw, v?)?, bodies: Default::default(), at: None, now: None };
		t.look(cx, vp, at);
		Some(t)
	}
	fn look(&mut self, cx: &mut Cx, vp: &Vp, at: Pos2) {
		if self.at.replace(at) == Some(at) {
			return;
		}
		self.now = self.sight.under(vp, at).and_then(|(id, h)| {
			let l = self.bodies.entry(id).or_insert_with(|| {
				let s = cx.scene();
				s.instances.iter().filter(|i| i.volume.is_none() && (i.root.idx + 1 == id || i.object.idx + 1 == id)).map(|i| body(&i.mesh, i.matrix)).collect()
			});
			l.iter().filter_map(|b| b.at(h.point)).min_by(|a, b| a.from.distance_squared(h.point).total_cmp(&b.from.distance_squared(h.point)))
		});
	}
}
impl Modal for Through {
	fn update(&mut self, cx: &mut Cx, ui: &mut Ui, vp: &Vp, _: Option<&View>) -> State {
		let m = super::modelling::mouse(ui);
		if cx.presses.drain(..).any(|p| p.key == Key::Escape) || m.right {
			cx.muted = m.right;
			return State::Cancelled;
		}
		self.look(cx, vp, m.at);
		cx.hint = tr(if self.now.is_some() { "Release: keep the thickness of this wall, Esc: cancel" } else { "No wall here: nothing lies behind the surface" }).into();
		if m.down {
			return State::Going;
		}
		let Some(s) = self.now else { return State::Cancelled };
		self.all.push(vec![s.from, s.to]);
		activate(ui, self.all.len() - 1);
		store(cx, &self.all);
		cx.commit();
		State::Done
	}
	fn front(&self, cx: &Cx, vp: &Vp, p: &egui::Painter) {
		self.all.iter().for_each(|r| draw(cx, vp, p, r, false));
		if let Some(s) = &self.now {
			draw(cx, vp, p, &[s.from, s.to], true);
			// end on, or shorter than its number
			if let Some(q) = vp.at(s.from) {
				overlays::write(p, q - egui::vec2(0.0, 18.0), &length(cx, s.thickness as f64), 12.0, Color32::WHITE);
			}
		}
	}
}
/// Whether the ruler tool is asked for a wall.
pub(super) fn asked(cx: &Cx, id: &str) -> bool {
	id == TOOL && cx.ctx.input(|i| i.modifiers.shift)
}
