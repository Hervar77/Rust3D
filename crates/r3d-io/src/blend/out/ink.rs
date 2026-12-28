//! Drawings: their layers, what those show over time, and lines and areas with the materials that hold their colours.
use super::data::{Layer, floats};
use super::*;
use r3d_2d::eval::{self, Ctx};
use r3d_core::{BlendMode, CapStyle, Drawing, DrawingLayer, DrawingShading, Interp, LoopMode, Material, PaintKind, Stroke};

/// The colours of a material for lines and areas. None: nobody has asked for one yet.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Ink {
	line: Option<Vec4>,
	area: Option<Vec4>,
}
impl Ink {
	fn fits(&self, o: &Ink) -> bool {
		(self.line.is_none() || o.line.is_none() || self.line == o.line) && (self.area.is_none() || o.area.is_none() || self.area == o.area)
	}
	fn with(&self, o: &Ink) -> Ink {
		Ink { line: self.line.or(o.line), area: self.area.or(o.area) }
	}
}
struct Pot {
	of: Id<Material>,
	ink: Ink,
}
/// With more colours than this the lines keep their own, in one material for all.
const POTS: usize = 200;
/// A drawing on the screen is counted in pixels: so many are one unit.
const PIXELS: f32 = 100.0;

/// Where a layer is, without the thing it follows.
fn own(l: &DrawingLayer) -> Mat4 {
	Mat4::from_translation(l.location - Vec3::Z * l.depth + l.pivot) * Mat4::from_mat3(r3d_core::euler_mat(l.rotation, RotationMode::Xyz)) * Mat4::from_scale(l.scale) * Mat4::from_translation(-l.pivot)
}

impl Out<'_> {
	pub fn drawing(&mut self, x: Ref, me: Id<Drawing>) {
		let doc = self.doc;
		let d = doc.drawings.get(me).unwrap();
		let k = if d.screen_space { 1.0 / PIXELS } else { 1.0 };
		if d.screen_space {
			self.note(format!("{}: a drawing on the screen lies in the scene there, {PIXELS} pixels to a unit", d.name));
		}
		let users: Vec<Id<Object>> = doc.objects.iter().filter(|(_, o)| o.data_id::<Drawing>() == Some(me)).map(|o| o.0).collect();
		let object = users.first().copied().unwrap_or(Id::NONE);
		let mut pots: Vec<Pot> = d.materials.iter().map(|m| Pot { of: *m, ink: self.inks.get(m).copied().unwrap_or_default() }).collect();
		let mut drawings = Vec::new();

		// ---- layers, every one below its group
		let root = self.m.fresh(x, "GreasePencilLayerTreeGroup", 1);
		self.m.num(root, "base.type", 1);
		self.m.num(root, "color_tag", -1);
		self.m.point(x, "root_group_ptr", Some(root));
		let mut order: Vec<(usize, String, Ref)> = Vec::new();
		let mut names: FxHashSet<String> = FxHashSet::default();
		let mut todo: Vec<(usize, Ref)> = (0..d.layers.len()).rev().filter(|i| { let p = &d.layers[*i].parent; p.is_empty() || !d.layers.iter().any(|l| l.group && l.name == *p) }).map(|i| (i, root)).collect();
		let mut seen: FxHashSet<usize> = todo.iter().map(|t| t.0).collect();
		let solo = d.layers.iter().any(|l| l.solo);
		while let Some((i, up)) = todo.pop() {
			let l = &d.layers[i];
			let r = self.m.fresh(x, if l.group { "GreasePencilLayerTreeGroup" } else { "GreasePencilLayer" }, 1);
			self.m.num(r, "base.type", l.group as i32);
			let name = (0..).map(|i| if i == 0 { l.name.clone() } else { format!("{}.{i:03}", l.name) }).find(|n| !names.contains(n)).unwrap();
			self.letters_at(r, "base.name", &name);
			names.insert(name.clone());
			self.m.point(r, "base.parent", Some(up));
			let hidden = if solo && !l.group { !eval::shows(d, l) } else { !l.visible };
			for (bit, on) in [(1, hidden), (2, l.locked), (16, d.shading == DrawingShading::Surface), (32, !l.use_onion_skin), (128, l.masks.is_empty())] {
				self.m.bits(r, "base.flag", bit, on);
			}
			self.m.push(up, "children", r);
			if l.group {
				self.m.num(r, "color_tag", -1);
				let kids: Vec<usize> = (0..d.layers.len()).rev().filter(|k| d.layers[*k].parent == l.name).filter(|k| seen.insert(*k)).collect();
				todo.extend(kids.into_iter().map(|k| (k, r)));
			} else {
				order.push((i, name, r));
			}
		}
		for (i, name, r) in &order {
			let l = &d.layers[*i];
			self.layer_of(*r, d, l, name, k);
			// ---- what it shows over time
			let times = self.times(d, l, object);
			let keys: Vec<i32> = times.iter().map(|t| t.0).collect();
			let v = self.m.fresh(x, "GreasePencilFrame", keys.len());
			for (n, (t, strokes)) in times.into_iter().enumerate() {
				let c = Ctx { object, ..Ctx::new(doc, d, t as f64) };
				let mut s: Vec<Stroke> = eval::sheet_from(&c, *i, &strokes).pieces.into_iter().map(eval::plain).collect();
				if k != 1.0 {
					s.iter_mut().for_each(|s| eval::transform(s, &Mat4::from_scale(Vec3::splat(k))));
				}
				let f = self.m.nth(v, n);
				self.m.num(f, "drawing_index", drawings.len() as f64);
				let g = self.lines(x, &s, &mut pots, &d.name);
				drawings.push(Some(g));
			}
			if !keys.is_empty() {
				self.m.raw(*r, "frames_storage.keys", bytemuck::cast_slice(&keys).to_vec());
				self.m.point(*r, "frames_storage.values", Some(v));
				self.m.num(*r, "frames_storage.size", keys.len() as f64);
			}
			if l.name == d.active_layer {
				self.m.point(x, "active_node", Some(*r));
			}
		}
		let tints: Vec<f32> = order.iter().flat_map(|(i, ..)| { let l = &d.layers[*i]; l.tint.extend(l.tint_factor).to_array() }).collect();
		if order.iter().any(|(i, ..)| d.layers[*i].tint_factor > 0.0) {
			self.attributes(x, "attribute_storage", vec![Layer("tint_color".into(), 10, 6, floats(&tints), order.len())]);
		}
		self.m.point_all(x, "drawing_array", &drawings);
		self.m.num(x, "drawing_array_size", drawings.len() as f64);

		// ---- looks
		let mats: Vec<Option<Ref>> = pots.iter().map(|p| self.pot(&d.name, p)).collect();
		self.m.point_all(x, "material_array", &mats);
		self.m.num(x, "material_array_size", mats.len() as f64);
		for o in users {
			// (an object has as many places for materials as what it shows)
			if let Some(r) = self.at.get(&o.into()).copied().filter(|_| !mats.is_empty()) {
				self.m.raw(r, "mat", vec![0; mats.len() * 8]);
				self.m.raw(r, "matbits", vec![0; mats.len()]);
				self.m.num(r, "totcol", mats.len() as f64);
				self.m.num(r, "actcol", 1);
				if d.in_front {
					self.set(r, "Object", "show_in_front", Got::Bool(true));
				}
			}
		}
		for (f, v) in [("num_frames_before", d.onion_before as f32), ("num_frames_after", d.onion_after as f32), ("opacity", d.onion_opacity)] {
			self.m.num(x, &format!("onion_skinning_settings.{f}"), v);
		}
		self.m.nums(x, "onion_skinning_settings.color_before", d.onion_color_before.to_array());
		self.m.nums(x, "onion_skinning_settings.color_after", d.onion_color_after.to_array());
	}
	/// Letters behind a pointer.
	fn letters_at(&mut self, r: Ref, path: &str, s: &str) {
		self.m.raw(r, path, s.bytes().chain([0]).collect());
	}
	fn layer_of(&mut self, r: Ref, d: &Drawing, l: &DrawingLayer, name: &str, k: f32) {
		let mut m = own(l);
		let mut follow = (l.follow, &l.follow_bone);
		let mut up = &l.parent;
		for _ in 0..64 {
			let Some(p) = d.layer(up).filter(|_| !up.is_empty()) else { break };
			m = own(p) * m;
			if follow.0 == Id::NONE {
				follow = (p.follow, &p.follow_bone);
			}
			up = &p.parent;
		}
		let (s, q, t) = r3d_core::decompose(m);
		self.m.nums(r, "translation", (t * k).to_array());
		self.m.nums(r, "rotation", r3d_core::data::mat_euler(q, RotationMode::Xyz).to_array());
		self.m.nums(r, "scale", s.to_array());
		self.m.nums(r, "parentinv", Mat4::IDENTITY.to_cols_array());
		if let Some(p) = self.give_id(follow.0) {
			self.m.point(r, "parent", Some(p));
			if !follow.1.is_empty() {
				self.letters_at(r, "parsubstr", follow.1);
			}
		}
		self.m.num(r, "opacity", l.opacity);
		let mode = [BlendMode::Normal, BlendMode::HardLight, BlendMode::Add, BlendMode::Subtract, BlendMode::Multiply].iter().position(|b| *b == l.blend);
		if mode.is_none() {
			self.note(format!("{}: the layer {name} lies plainly over the others there, not by {}", d.name, word(&l.blend)));
		}
		self.m.num(r, "blend_mode", mode.unwrap_or(0) as f64);
		for n in &l.masks {
			let x = self.m.fresh(r, "GreasePencilLayerMask", 1);
			self.letters_at(x, "layer_name", n);
			self.m.bits(x, "flag", 2, l.invert_mask);
			self.m.push(r, "masks", x);
		}
		if l.effects.iter().any(|m| m.show_render) {
			self.note(format!("{}: the effects of its layers are left out", d.name));
		}
		if l.mask_only || l.mask_luma && !l.masks.is_empty() {
			self.note(format!("{}: layers that are only masks show there, and masks count by how dense they are", d.name));
		}
	}
	/// The frames where a layer shows something else, and its strokes there. What moves by itself has a drawing on every frame.
	fn times<'d>(&mut self, d: &'d Drawing, l: &'d DrawingLayer, object: Id<Object>) -> Vec<(i32, std::borrow::Cow<'d, [Stroke]>)> {
		let doc = self.doc;
		let own = doc.objects.get(object).map_or(&[][..], |o| &o.modifiers[..]);
		let c = |t: i32| Ctx { object, ..Ctx::new(doc, d, t as f64) };
		let changes = l.time_offset != 0.0 || l.time_scale != 1.0 || l.time_loop != LoopMode::None || l.use_time || !l.cues.is_empty() || l.frames.iter().any(|f| f.tween != Interp::Constant) || own.iter().chain(&l.modifiers).any(|m| m.kind == "draw_time" && m.show_render);
		if own.iter().chain(&l.modifiers).chain(l.frames.iter().flat_map(|f| f.strokes.iter()).flat_map(|s| &s.modifiers)).any(|m| m.show_render) {
			self.note(format!("{}: what its modifiers do is in the lines themselves, as it is on the frame of each drawing", d.name));
		}
		if !changes {
			return l.frames.iter().map(|f| (f.frame, std::borrow::Cow::Borrowed(&f.strokes[..]))).collect();
		}
		let s = doc.active_scene();
		let first = l.frames.first().map_or(s.frame_start, |f| f.frame.min(s.frame_start));
		let mut last = None;
		let mut out = Vec::new();
		for t in first..=s.frame_end.max(l.frames.last().map_or(0, |f| f.frame)) {
			let u = r3d_2d::modify::time(&c(t), l);
			let now = eval::drawing_at(l, u);
			if now != last {
				out.push((t, eval::strokes_at(l, u)));
			}
			last = now;
		}
		out
	}
	/// Strokes as curves. Contours of one stroke fill together.
	fn lines(&mut self, x: Ref, l: &[Stroke], pots: &mut Vec<Pot>, who: &str) -> Ref {
		let r = self.m.fresh(x, "GreasePencilDrawing", 1);
		let (mut ends, mut p, mut wide, mut thin) = (vec![0u32], Vec::<Vec3>::new(), Vec::<f32>::new(), Vec::<f32>::new());
		let (mut paint, mut left, mut right) = (Vec::<Vec4>::new(), Vec::<Vec3>::new(), Vec::<Vec3>::new());
		let (mut kind, mut closed, mut mat, mut soft, mut flat, mut bare, mut area) = (Vec::<u8>::new(), Vec::<u8>::new(), Vec::<i32>::new(), Vec::<f32>::new(), Vec::<u8>::new(), Vec::<u8>::new(), Vec::<i32>::new());
		let (mut dense, mut tint) = (Vec::<f32>::new(), Vec::<Vec4>::new());
		for (n, s) in l.iter().enumerate() {
			let mut plain = |c: Vec4, p: &r3d_core::Paint| {
				if p.kind == PaintKind::Solid {
					return c;
				}
				self.note(format!("{who}: gradients and pictures are plain colours there"));
				if p.stops.is_empty() { c } else { p.stops.iter().map(|s| s.color).sum::<Vec4>() / p.stops.len() as f32 * Vec4::ONE.with_w(c.w) }
			};
			let mut want = Ink { line: s.stroke.then(|| plain(s.stroke_color, &s.stroke_paint)), area: s.fill.then(|| plain(s.fill_color, &s.fill_paint)) };
			if want == Ink::default() {
				continue;
			}
			if !s.dash.is_empty() || s.trim_start > 0.0 || s.trim_end < 1.0 {
				self.note(format!("{who}: dashed and partly drawn lines are whole there"));
			}
			let (mut over, mut fade) = ((None, None), (1.0, 1.0));
			let at = Self::dip(pots, s.material, &want).unwrap_or_else(|| {
				// each colour on its own, over white
				let white = Ink { line: Some(Vec4::ONE), area: Some(Vec4::ONE) };
				over = (want.line.take().map(|c| c.with_w(1.0)), want.area.take().map(|c| c.with_w(1.0)));
				fade = (s.stroke_color.w, s.fill_color.w);
				pots.iter().position(|p| p.ink == white).unwrap_or_else(|| {
					pots.push(Pot { of: Id::NONE, ink: white });
					pots.len() - 1
				})
			});
			for c in r3d_2d::geo::contours(s) {
				let curved = s.handles.len() == s.points.len();
				for i in c {
					p.push(s.points[i]);
					wide.push(s.width * 0.5 * s.pressure.get(i).copied().unwrap_or(1.0));
					thin.push(s.alpha * fade.0 * s.opacity.get(i).copied().unwrap_or(1.0));
					let own = s.colors.get(i).copied().unwrap_or(Vec4::ZERO);
					paint.push(over.0.map_or(own, |c| c.truncate().lerp(own.truncate(), own.w).extend(1.0)));
					let h = if curved { s.handles[i] } else { let q = s.points[i]; [q.x, q.y, q.z, q.x, q.y, q.z] };
					left.push(Vec3::from_slice(&h[..3]));
					right.push(Vec3::from_slice(&h[3..]));
				}
				ends.push(p.len() as u32);
				kind.push(if curved { 2 } else { 1 });
				closed.push(s.cyclic as u8);
				mat.push(at as i32);
				soft.push(1.0 - s.hardness);
				flat.push((s.cap != CapStyle::Round) as u8);
				bare.push(!s.stroke as u8);
				area.push(if s.fill { n as i32 + 1 } else { 0 });
				dense.push(s.alpha * fade.1);
				tint.push(over.1.unwrap_or(Vec4::ZERO));
			}
		}
		let (n, k) = (p.len(), kind.len());
		self.m.num(r, "geometry.point_size", n as f64);
		self.m.num(r, "geometry.curve_size", k as f64);
		if k == 0 {
			return r;
		}
		self.m.raw(r, "geometry.curve_offsets", bytemuck::cast_slice(&ends).to_vec());
		let point = |name: &str, kind: i64, b: &[u8]| Layer(name.into(), kind, 0, b.to_vec(), n);
		let curve = |name: &str, kind: i64, b: &[u8]| Layer(name.into(), kind, 4, b.to_vec(), k);
		let mut l = vec![
			point("position", 7, bytemuck::cast_slice(&p)),
			point("radius", 5, bytemuck::cast_slice(&wide)),
			point("opacity", 5, bytemuck::cast_slice(&thin)),
			curve("curve_type", 1, &kind),
			curve("cyclic", 0, &closed),
			curve("material_index", 3, bytemuck::cast_slice(&mat)),
			curve("softness", 5, bytemuck::cast_slice(&soft)),
			curve("start_cap", 1, &flat),
			curve("end_cap", 1, &flat),
			curve("hide_stroke", 0, &bare),
			curve("fill_id", 3, bytemuck::cast_slice(&area)),
			curve("fill_opacity", 5, bytemuck::cast_slice(&dense)),
		];
		if paint.iter().any(|c| c.w > 0.0) {
			l.push(point("vertex_color", 10, bytemuck::cast_slice(&paint)));
		}
		if tint.iter().any(|c| c.w > 0.0) {
			l.push(curve("fill_color", 10, bytemuck::cast_slice(&tint)));
		}
		if kind.contains(&2) {
			l.push(point("handle_left", 7, bytemuck::cast_slice(&left)));
			l.push(point("handle_right", 7, bytemuck::cast_slice(&right)));
			l.push(point("handle_type_left", 1, &vec![0; n]));
			l.push(point("handle_type_right", 1, &vec![0; n]));
			l.push(curve("resolution", 3, bytemuck::cast_slice(&vec![12i32; k])));
		}
		self.attributes(r, "geometry.attribute_storage", l);
		r
	}
	/// The material with these colours: that of the stroke if it is free for them. None: there are too many.
	fn dip(l: &mut Vec<Pot>, at: i32, want: &Ink) -> Option<usize> {
		let at = at.max(0) as usize;
		let i = if l.get(at).is_some_and(|p| p.ink.fits(want)) {
			at
		} else if let Some(i) = l.iter().position(|p| p.of == Id::NONE && p.ink.fits(want) || p.ink == *want) {
			i
		} else if l.len() < POTS {
			l.push(Pot { of: Id::NONE, ink: Ink::default() });
			l.len() - 1
		} else {
			return None;
		};
		l[i].ink = l[i].ink.with(want);
		Some(i)
	}
	fn pot(&mut self, who: &str, p: &Pot) -> Option<Ref> {
		let r = match self.give_id(p.of) {
			Some(r) => r,
			None => {
				let c = p.ink.area.or(p.ink.line).unwrap_or(Vec4::ONE);
				let hex: String = c.truncate().to_array().iter().map(|v| format!("{:02x}", (r3d_2d::raster::ink::srgb(*v).clamp(0.0, 1.0) * 255.0).round() as u8)).collect();
				self.copy("MA", "Material", &format!("{who} {hex}"), &["adt", "gp_style"])
			}
		};
		if p.of != Id::NONE {
			self.inks.insert(p.of, p.ink);
		}
		let g = self.m.part(r, "gp_style").unwrap_or_else(|| {
			let like = self.m.base.ids("MA").find(|a| a.id() == "Ink").and_then(|a| a.ptr("gp_style")).unwrap();
			let g = self.m.copy(&like, Some(r), &["sima", "ima"]);
			self.m.point(r, "gp_style", Some(g));
			g
		});
		self.m.bits(g, "flag", 256, p.ink.line.is_some() || p.ink.area.is_none());
		self.m.bits(g, "flag", 512, p.ink.area.is_some());
		if let Some(c) = p.ink.line {
			self.m.nums(g, "stroke_rgba", c.to_array());
		}
		if let Some(c) = p.ink.area {
			self.m.nums(g, "fill_rgba", c.to_array());
		}
		Some(r)
	}
}
