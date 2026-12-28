//! What objects show, and what these need: the other way round of ../data.rs and ../shapes.rs.
use super::super::data::letters;
use super::super::file::At;
use super::super::make::Ref;
use super::super::rna::Got;
use super::{Out, nodes};
use crate::common;
use glam::{Mat3, Vec3};
use r3d_core::{AlphaMode, AreaShape, Armature, AttrData, Bone, Camera, CameraKind, ColorSpace, Curve, CurveHandle, CurvePoint, DataKind, DataRef, DisplacementMode, Document, Domain, FillMode, Font, Hair, Id, Image, ImageSource, Lattice, Light, LightKind, Material, Mesh, MistFalloff, PanoKind, Pixels, SequenceMode, Sound, Spline, SplineKind, Text, TextAlign, TreeKind, Value, VelocityUnit, Volume, World, attr};
use rustc_hash::FxHashMap;
use std::path::Path;

/// Attributes: name, number of the kind, number of the domain, values and how many.
pub(super) struct Layer(pub String, pub i64, pub i64, pub Vec<u8>, pub usize);
fn layer(name: &str, d: Domain, v: &AttrData) -> Layer {
	let (k, b): (i64, &[u8]) = match v {
		AttrData::Bool(b) => (0, b),
		AttrData::I32(b) => (3, bytemuck::cast_slice(b)),
		AttrData::F32(b) => (5, bytemuck::cast_slice(b)),
		AttrData::Vec2(b) => (6, bytemuck::cast_slice(b)),
		AttrData::Vec3(b) => (7, bytemuck::cast_slice(b)),
		AttrData::Vec4(b) => (10, bytemuck::cast_slice(b)),
	};
	Layer(name.into(), k, match d { Domain::Vertex => 0, Domain::Edge => 1, Domain::Face => 2, Domain::Corner => 3 }, b.to_vec(), v.len())
}
pub(super) fn floats(l: &[f32]) -> Vec<u8> {
	bytemuck::cast_slice(l).to_vec()
}

pub fn materials(doc: &Document, d: DataRef) -> &[Id<Material>] {
	match d.kind {
		DataKind::Mesh => doc.meshes.get(d.id().unwrap()).map(|m| &m.materials[..]),
		DataKind::Curve => doc.curves.get(d.id().unwrap()).map(|m| &m.materials[..]),
		DataKind::Volume => doc.volumes.get(d.id().unwrap()).map(|m| &m.materials[..]),
		DataKind::Hair => doc.hairs.get(d.id().unwrap()).map(|m| &m.materials[..]),
		_ => None,
	}
	.unwrap_or_default()
}
/// Bones so that everybody comes after the parent.
pub fn parents_first(a: &Armature) -> Vec<&Bone> {
	let mut kids: FxHashMap<&str, Vec<&Bone>> = FxHashMap::default();
	for b in &a.bones {
		kids.entry(if a.bone(&b.parent).is_some() { &b.parent } else { "" }).or_default().push(b);
	}
	let mut out = Vec::with_capacity(a.bones.len());
	let mut todo: Vec<&Bone> = kids.get("").into_iter().flatten().rev().copied().collect();
	while let Some(b) = todo.pop() {
		out.push(b);
		todo.extend(kids.get(b.name.as_str()).into_iter().flatten().rev());
	}
	out
}
fn hand(h: CurveHandle) -> u8 {
	match h { CurveHandle::Free => 0, CurveHandle::Auto => 1, CurveHandle::Vector => 2, CurveHandle::Aligned => 3 }
}
fn bezier(p: &CurvePoint) -> [u8; 72] {
	let mut b = [0; 72];
	for (i, v) in [p.left, p.co, p.right].iter().flat_map(|v| v.to_array()).chain([p.tilt, 0.0, p.radius]).enumerate() {
		b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
	}
	// interpolation, handles, selection of all three, hidden
	b[48..55].copy_from_slice(&[2, hand(p.left_type), hand(p.right_type), p.selected as u8, p.selected as u8, p.selected as u8, p.hidden as u8]);
	b
}
fn point(p: &CurvePoint) -> [u8; 36] {
	let mut b = [0; 36];
	for (i, v) in [p.co.x, p.co.y, p.co.z, p.weight, p.tilt, 1.0].iter().enumerate() {
		b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
	}
	(b[24], b[26]) = (p.selected as u8, p.hidden as u8);
	b[28..32].copy_from_slice(&p.radius.to_le_bytes());
	b
}
/// A curve through its points as the Bezier curve with the same form.
fn as_bezier(s: &Spline) -> Vec<CurvePoint> {
	let n = s.points.len();
	let at = |i: isize| s.points[if s.cyclic { i.rem_euclid(n as isize) } else { i.clamp(0, n as isize - 1) } as usize].co;
	s.points.iter().enumerate().map(|(i, p)| {
		let d = (at(i as isize + 1) - at(i as isize - 1)) / 6.0;
		CurvePoint { left: p.co - d, right: p.co + d, left_type: CurveHandle::Free, right_type: CurveHandle::Free, ..p.clone() }
	}).collect()
}
/// The knots of a NURBS curve as the file has them; they run on over the start of a closed one. Without them the curve is not
/// there. None: pieces of `k` points that do not come out even, where there is no curve either.
fn knots(n: usize, k: usize, cyclic: bool, ends: bool, bezier: bool) -> Option<Vec<f32>> {
	let bezier = bezier && k > 2;
	if bezier && (cyclic && !n.is_multiple_of(k - 1) || !cyclic && !ends && n <= k) {
		return None;
	}
	let all = 0..n + k + if cyclic { k - 1 } else { 0 };
	let of = |i: usize| match (cyclic, ends, bezier) {
		(_, false, false) => i,
		(_, false, true) => i.checked_sub(2).map_or(0, |i| i / (k - 1) + 1),
		(false, true, true) => (i.max(k).min(n) - k) / (k - 1) + (i >= k) as usize,
		(false, true, false) => i.clamp(k - 1, n) + 1 - k,
		(true, true, true) => (i + k - 2) / (k - 1),
		(true, true, false) => match i.checked_sub(1) { None => 0, Some(i) => 1 + (i % n).saturating_sub(k - 2) + i / n * (n + 2 - k) },
	};
	Some(all.map(|i| of(i) as f32).collect())
}

impl Out<'_> {
	/// The datablock without what it holds.
	pub fn start(&mut self, r: DataRef, name: &str) -> Option<Ref> {
		let d = self.doc;
		let slots = ["adt", "mat"];
		Some(match r.kind {
			DataKind::Object => self.copy("OB", "Bare", name, &["constraints", "adt"]),
			DataKind::Collection => self.copy("GR", "Collection", name, &["gobject", "children"]),
			DataKind::Mesh => self.copy("ME", "Mesh", name, &["adt", "mat", "key", "poly_offset_indices", "attribute_storage.dna_attributes", "attribute_storage.dna_attributes_num", "vdata.layers", "vertex_group_names", "active_color_attribute", "default_color_attribute", "active_uv_map_attribute", "default_uv_map_attribute"]),
			DataKind::Curve => {
				let text = d.curves.get(r.id()?)?.text.enabled;
				self.copy("CU", if text { "Text" } else { "Curve" }, name, &["adt", "mat", "nurb", "str", "strinfo", "tb"])
			}
			DataKind::Light => {
				let like = Self::light_like(d.lights.get(r.id()?)?);
				self.copy("LA", like, name, &["adt", "nodetree"])
			}
			DataKind::Camera => self.copy("CA", "Camera", name, &["adt", "bg_images"]),
			DataKind::Armature => self.copy("AR", "Armature", name, &["adt", "bonebase", "act_bone", "collections", "collection_array"]),
			DataKind::Lattice => self.copy("LT", "Lattice", name, &["adt", "def", "dvert", "key"]),
			DataKind::Hair => self.copy("CV", "Hair", name, &["adt", "mat", "geometry.curve_offsets", "geometry.attribute_storage.dna_attributes"]),
			DataKind::Drawing => self.copy("GP", "Drawing", name, &["adt", "drawing_array", "root_group_ptr", "active_node", "material_array", "attribute_storage.dna_attributes", "attribute_storage.dna_attributes_num"]),
			DataKind::Volume => self.copy("VO", "Volume", name, &slots),
			DataKind::Sound => self.copy("SK", "Speaker", name, &["adt"]),
			DataKind::Material => self.copy("MA", "Material", name, &["adt", "nodetree", "gp_style"]),
			DataKind::World => self.copy("WO", "World", name, &["adt", "nodetree"]),
			DataKind::Image => {
				let made = d.images.get(r.id()?)?.source == ImageSource::Generated;
				self.copy("IM", if made { "Made" } else { "Beside" }, name, &["packedfiles"])
			}
			DataKind::NodeGroup => {
				let kind = d.node_groups.get(r.id()?)?.nodes.kind;
				let like = nodes::zoo(kind)?;
				self.copy("NT", like, name, &["adt", "nodes", "links", "tree_interface.root_panel.items_array", "description"])
			}
			DataKind::Text => self.copy("TX", "Words", name, &["lines", "curl", "sell"]),
			DataKind::Font => self.copy("VF", "Bfont Regular", name, &[]),
			_ => return None,
		})
	}
	pub fn content(&mut self, x: Ref, r: DataRef) {
		let d = self.doc;
		let props = match r.kind {
			DataKind::Mesh => {
				let m = d.meshes.get(r.id().unwrap()).unwrap();
				self.mesh(x, m, r);
				&m.props
			}
			DataKind::Curve => {
				let c = d.curves.get(r.id().unwrap()).unwrap();
				self.curve(x, c);
				&c.props
			}
			DataKind::Armature => {
				let a = d.armatures.get(r.id().unwrap()).unwrap();
				self.armature(x, a);
				&a.props
			}
			DataKind::Light => {
				let l = d.lights.get(r.id().unwrap()).unwrap();
				self.light(x, l, r);
				&l.props
			}
			DataKind::Camera => {
				let c = d.cameras.get(r.id().unwrap()).unwrap();
				self.camera(x, c);
				&c.props
			}
			DataKind::Lattice => {
				let l = d.lattices.get(r.id().unwrap()).unwrap();
				self.lattice(x, l);
				&l.props
			}
			DataKind::Hair => {
				let h = d.hairs.get(r.id().unwrap()).unwrap();
				self.hair(x, h);
				&h.props
			}
			DataKind::Drawing => {
				self.drawing(x, r.id().unwrap());
				&d.drawings.get(r.id().unwrap()).unwrap().props
			}
			DataKind::Volume => {
				let v = d.volumes.get(r.id().unwrap()).unwrap();
				self.volume(x, v);
				&v.props
			}
			DataKind::Sound => {
				let s = d.sounds.get(r.id().unwrap()).unwrap();
				self.speaker(x, s);
				&s.props
			}
			DataKind::Material => {
				let m = d.materials.get(r.id().unwrap()).unwrap();
				self.material(x, m, r);
				&m.props
			}
			DataKind::World => {
				let w = d.worlds.get(r.id().unwrap()).unwrap();
				self.world(x, w, r);
				&w.props
			}
			DataKind::Image => {
				let i = d.images.get(r.id().unwrap()).unwrap();
				self.image(x, i);
				&i.props
			}
			DataKind::NodeGroup => {
				let g = d.node_groups.get(r.id().unwrap()).unwrap();
				self.group(x, g, r);
				&g.props
			}
			DataKind::Text => {
				let t = d.texts.get(r.id().unwrap()).unwrap();
				self.words(x, t);
				&t.props
			}
			DataKind::Font => {
				let f = d.fonts.get(r.id().unwrap()).unwrap();
				self.letters(x, f);
				&f.props
			}
			_ => return,
		};
		self.props(x, "id.properties", props);
		if let Some(n) = self.slots.get(&r).copied().filter(|n| *n > 0) {
			let l = materials(d, r).to_vec();
			let l: Vec<Option<Ref>> = (0..n).map(|i| l.get(i).and_then(|m| self.give_id(*m))).collect();
			self.m.point_all(x, "mat", &l);
			self.m.num(x, "totcol", n as f64);
		}
	}
	/// A file named in the document, the way the new file calls it.
	pub(super) fn there(&self, p: &str) -> String {
		let full = Path::new(p);
		let rel = full.strip_prefix(&self.dir).ok().filter(|_| !self.dir.as_os_str().is_empty()).map(|r| format!("//{}", r.display()));
		rel.unwrap_or_else(|| p.to_string()).replace('\\', "/")
	}
	fn pack(&mut self, x: Ref, b: Vec<u8>) -> Ref {
		let p = self.m.fresh(x, "PackedFile", 1);
		self.m.num(p, "size", b.len() as f64);
		self.m.raw(p, "data", b);
		p
	}
	pub(super) fn attributes(&mut self, x: Ref, at: &str, l: Vec<Layer>) {
		let a = self.m.fresh(x, "Attribute", l.len());
		self.m.point(x, &format!("{at}.dna_attributes"), Some(a));
		self.m.num(x, &format!("{at}.dna_attributes_num"), l.len() as f64);
		for (i, Layer(name, kind, domain, b, n)) in l.into_iter().enumerate() {
			let a = self.m.nth(a, i);
			self.m.text(a, "name", &name);
			self.m.num(a, "data_type", kind as f64);
			self.m.num(a, "domain", domain as f64);
			let d = self.m.fresh(x, "AttributeArray", 1);
			self.m.num(d, "size", n as f64);
			if !b.is_empty() {
				self.m.raw(d, "data", b);
			}
			self.m.point(a, "data", Some(d));
		}
	}

	// ---- meshes
	pub(super) fn mesh(&mut self, x: Ref, m: &Mesh, of: DataRef) {
		for (f, n) in [("totvert", m.verts()), ("totedge", m.edges.len()), ("totpoly", m.faces()), ("totloop", m.corners())] {
			self.m.num(x, f, n as f64);
		}
		if m.faces() > 0 {
			self.m.raw(x, "poly_offset_indices", bytemuck::cast_slice(&m.face_offsets).to_vec());
		}
		let mut l = vec![layer("position", Domain::Vertex, &AttrData::Vec3(m.positions.clone())), Layer(".edge_verts".into(), 4, 1, bytemuck::cast_slice(&m.edges).to_vec(), m.edges.len())];
		for (n, v) in [(".corner_vert", &m.corner_verts), (".corner_edge", &m.corner_edges)] {
			l.push(Layer(n.into(), 3, 3, bytemuck::cast_slice(v).to_vec(), v.len()));
		}
		for (n, a) in &m.attrs {
			let name = match n.as_str() {
				attr::SEAM => "uv_seam".to_string(),
				attr::HIDE_FACE => ".hide_poly".into(),
				attr::SEL_FACE => ".select_poly".into(),
				attr::SEL_UV => continue,
				attr::PIN_UV => format!(".pn.{}", m.active_uv),
				n if n.starts_with(attr::GROUP) => continue,
				n => n.to_string(),
			};
			l.push(layer(&name, a.domain, &a.data));
		}
		self.attributes(x, "attribute_storage", l);
		let has = |n: &str| m.attrs.contains_key(n);
		for (f, n) in [("active_uv_map_attribute", &m.active_uv), ("default_uv_map_attribute", &m.active_uv), ("active_color_attribute", &m.active_color), ("default_color_attribute", &m.active_color)] {
			if has(n) {
				self.m.text(x, f, n);
			}
		}
		// ---- vertex groups: every point has a list of its own
		let names = m.group_names();
		self.weights(x, &names, &names.iter().map(|n| m.group(n).map_or(&[][..], |g| g)).collect::<Vec<_>>(), m.verts());
		self.m.num(x, "vertex_group_active_index", names.iter().position(|n| *n == m.active_group).map_or(0, |i| i + 1).max(!names.is_empty() as usize) as f64);
		if !m.multires.levels.is_empty() {
			self.lost.add("the levels of sculpting are left out; bake them into a displacement map to keep them".into(), &m.name);
		}
		if m.shape_keys.is_empty() {
			return;
		}
		// ---- shape keys: a datablock of their own
		let base = self.m.base.ids("KE").next().unwrap();
		let like = base.list("block")[0];
		let k = self.m.copy(&base, None, &["adt", "block", "refkey"]);
		self.title(k, "KE", "Key");
		self.m.point(x, "key", Some(k));
		self.m.point(k, "from", Some(x));
		self.m.num(k, "type", !m.shape_absolute as u8);
		self.m.num(k, "ctime", m.shape_time);
		self.m.num(k, "totkey", m.shape_keys.len() as f64);
		self.m.num(k, "uidgen", m.shape_keys.len() as f64 + 1.0);
		self.keys.insert(of, k);
		for (i, s) in m.shape_keys.iter().enumerate() {
			let b = self.m.copy(&like, Some(k), &["data"]);
			self.m.push(k, "block", b);
			if i == 0 {
				self.m.point(k, "refkey", Some(b));
			}
			self.m.text(b, "name", &s.name);
			self.m.text(b, "vgroup", &s.vertex_group);
			let to = m.shape_keys.iter().position(|o| o.name == s.relative_to).unwrap_or(0);
			for (f, v) in [("curval", s.value), ("slidermin", s.slider_min), ("slidermax", s.slider_max), ("pos", s.frame / 100.0), ("relative", to as f32), ("uid", i as f32 + 1.0), ("totelem", s.positions.len() as f32)] {
				self.m.num(b, f, v);
			}
			self.set(b, "ShapeKey", "mute", Got::Bool(s.mute));
			self.m.raw(b, "data", bytemuck::cast_slice(&s.positions).to_vec());
		}
	}
	fn weights(&mut self, x: Ref, names: &[String], g: &[&[f32]], n: usize) {
		for name in names {
			let d = self.m.fresh(x, "bDeformGroup", 1);
			self.m.text(d, "name", name);
			self.m.push(x, "vertex_group_names", d);
		}
		if names.is_empty() || n == 0 {
			return;
		}
		let v = self.m.fresh(x, "MDeformVert", n);
		for i in 0..n {
			let l: Vec<[u8; 8]> = g.iter().enumerate().filter_map(|(k, g)| Some((k, *g.get(i)?))).filter(|w| w.1 != 0.0).map(|(k, w)| ((w.to_bits() as u64) << 32 | k as u64).to_le_bytes()).collect();
			if !l.is_empty() {
				let w = self.m.fresh(x, "MDeformWeight", l.len());
				self.m.fill(w, l.as_flattened());
				let mut b = self.m.address(w).to_le_bytes().to_vec();
				b.extend((l.len() as u64).to_le_bytes());
				let at = self.m.nth(v, i);
				self.m.fill(at, &b);
			}
		}
		let c = self.m.fresh(x, "CustomDataLayer", 1);
		self.m.num(c, "type", 2);
		self.m.point(c, "data", Some(v));
		self.m.point(x, "vdata.layers", Some(c));
		self.m.num(x, "vdata.totlayer", 1);
		self.m.num(x, "vdata.maxlayer", 1);
	}

	// ---- curves
	fn curve(&mut self, x: Ref, c: &Curve) {
		let ty = if c.text.enabled { "TextCurve" } else { "Curve" };
		self.choose(x, ty, "dimensions", if c.flat || c.text.enabled { "2d" } else { "3d" });
		for (f, v) in [("ext1", c.extrude), ("width", c.offset + 1.0), ("ext2", c.bevel_depth), ("bevfac1", c.bevel_start), ("bevfac2", c.bevel_end)] {
			self.m.num(x, f, v);
		}
		self.m.num(x, "bevresol", c.bevel_resolution);
		self.m.num(x, "pathlen", c.path_duration);
		self.set(x, ty, "use_fill_caps", Got::Bool(c.fill_caps));
		// nothing follows a curve without it
		self.set(x, ty, "use_path", Got::Bool(!c.text.enabled));
		self.choose(x, ty, "twist_mode", &c.twist_mode);
		let fill = match c.fill { FillMode::Full if !c.flat => 0, FillMode::Front => 2, FillMode::Back => 4, FillMode::None => 0, _ => 6 };
		self.m.bits(x, "flag", 6, false);
		self.m.bits(x, "flag", fill, true);
		let (bevel, taper) = (self.give_id(c.bevel_object), self.give_id(c.taper_object));
		self.m.point(x, "bevobj", bevel);
		self.m.point(x, "taperobj", taper);
		self.choose(x, ty, "bevel_mode", if bevel.is_some() { "object" } else { "round" });
		if c.text.enabled {
			return self.text(x, c);
		}
		let kinds: Vec<At> = self.m.base.ids("CU").find(|a| a.id() == "Curve").unwrap().list("nurb");
		for s in &c.splines {
			let made;
			let (kind, points) = match s.kind {
				SplineKind::CatmullRom => {
					made = as_bezier(s);
					("bezier", &made)
				}
				SplineKind::Bezier => ("bezier", &s.points),
				SplineKind::Nurbs => ("nurbs", &s.points),
				SplineKind::Poly => ("poly", &s.points),
			};
			let like = kinds.iter().find(|k| super::rna::word(k, "Spline", "type") == kind).unwrap();
			let n = self.m.copy(like, Some(x), &["bp", "bezt", "knotsu", "knotsv"]);
			self.m.push(x, "nurb", n);
			self.m.num(n, "pntsu", points.len() as f64);
			self.m.num(n, "pntsv", 1);
			self.m.num(n, "resolu", s.resolution);
			let order = (s.order.max(2) as usize).min(points.len().max(2));
			self.m.num(n, "orderu", order as f64);
			self.m.num(n, "mat_nr", s.material);
			self.switch(n, "Spline", &[("use_cyclic_u", s.cyclic), ("use_endpoint_u", s.endpoint), ("use_bezier_u", s.bezier), ("use_smooth", s.smooth)]);
			let (field, of, b) = if kind == "bezier" { ("bezt", "BezTriple", points.iter().flat_map(bezier).collect::<Vec<u8>>()) } else { ("bp", "BPoint", points.iter().flat_map(point).collect()) };
			let p = self.m.fresh(x, of, points.len());
			self.m.fill(p, &b);
			self.m.point(n, field, Some(p));
			if kind == "nurbs" && let Some(k) = knots(points.len(), order, s.cyclic, s.endpoint, s.bezier) {
				self.m.raw(n, "knotsu", floats(&k));
			}
		}
	}
	fn text(&mut self, x: Ref, c: &Curve) {
		let t = &c.text;
		let k = letters(self.doc.fonts.get(t.font));
		for (f, v) in [("fsize", t.size / k), ("shear", t.shear), ("spacing", 1.0 + (t.char_spacing - 1.0) * 0.55 * k / 0.5), ("wordspace", t.word_spacing), ("linedist", t.line_spacing * k)] {
			self.m.num(x, f, v);
		}
		self.choose(x, "TextCurve", "align_x", match t.align { TextAlign::Left => "left", TextAlign::Center => "center", TextAlign::Right => "right", TextAlign::Justify => "justify" });
		let n = t.body.chars().count();
		self.m.text(x, "str", &t.body);
		self.m.num(x, "len", t.body.len() as f64);
		self.m.num(x, "len_wchar", n as f64);
		self.m.num(x, "pos", n as f64);
		let i = self.m.fresh(x, "CharInfo", n + 1);
		self.m.point(x, "strinfo", Some(i));
		let b = self.m.fresh(x, "TextBox", 1);
		self.m.num(b, "w", t.box_width);
		self.m.point(x, "tb", Some(b));
		self.m.num(x, "totbox", 1);
		let own = self.give_id(t.font);
		let plain = match self.font {
			Some(f) => f,
			None => {
				let f = self.copy("VF", "Bfont Regular", "Bfont Regular", &[]);
				self.font = Some(f);
				f
			}
		};
		for f in ["vfont", "vfontb", "vfonti", "vfontbi"] {
			self.m.point(x, f, own.or(Some(plain)));
		}
	}
	fn letters(&mut self, x: Ref, f: &Font) {
		let on = Path::new(&f.path).is_file();
		let name = self.there(&f.path);
		self.m.text(x, "name", if f.path.is_empty() { &f.name } else { &name });
		if !on && !f.data.is_empty() {
			let p = self.pack(x, f.data.to_vec());
			self.m.point(x, "packedfile", Some(p));
		}
	}
	fn words(&mut self, x: Ref, t: &Text) {
		let mut first = None;
		for l in t.body.split('\n') {
			let n = self.m.fresh(x, "TextLine", 1);
			self.m.text(n, "line", l);
			self.m.num(n, "len", l.len() as f64);
			self.m.push(x, "lines", n);
			first = first.or(Some(n));
		}
		self.m.point(x, "curl", first);
		self.m.point(x, "sell", first);
		self.m.num(x, "curc", 0);
		self.m.num(x, "selc", 0);
	}

	// ---- bones, lattices, hair
	fn armature(&mut self, x: Ref, a: &Armature) {
		let like = self.m.base.ids("AR").next().unwrap().list("bonebase")[0];
		self.choose(x, "Armature", "display_type", &a.display);
		self.choose(x, "Armature", "pose_position", if a.rest_position { "rest" } else { "pose" });
		self.switch(x, "Armature", &[("show_names", a.show_names), ("show_axes", a.show_axes)]);
		let list = parents_first(a);
		let mut made: FxHashMap<&str, Ref> = FxHashMap::default();
		for b in &list {
			let r = self.m.copy(&like, Some(x), &["parent", "childbase", "prop"]);
			let up = made.get(b.parent.as_str()).copied();
			made.insert(&b.name, r);
			self.m.text(r, "name", &b.name);
			self.m.point(r, "parent", up);
			match up {
				Some(p) => self.m.push(p, "childbase", r),
				None => self.m.push(x, "bonebase", r),
			}
			let rest = b.rest();
			let p = a.bone(&b.parent).filter(|_| up.is_some());
			let back = p.map_or(Mat3::IDENTITY, |p| Mat3::from_mat4(p.rest()).inverse());
			let from = p.map_or(Vec3::ZERO, |p| p.tail);
			let own = back * Mat3::from_mat4(rest);
			// the turn about itself, seen from the parent
			let y = own.y_axis.normalize_or(Vec3::Y);
			let left = glam::Quat::from_mat4(&Bone { head: Vec3::ZERO, tail: y, roll: 0.0, ..Default::default() }.rest()).inverse() * glam::Quat::from_mat3(&own);
			let turn = |r: f32| (r + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
			self.m.nums(r, "head", (back * (b.head - from)).to_array());
			self.m.nums(r, "tail", (back * (b.tail - from)).to_array());
			self.m.num(r, "roll", turn(2.0 * left.y.atan2(left.w)));
			self.m.nums(r, "bone_mat", own.to_cols_array());
			self.m.nums(r, "arm_head", b.head.to_array());
			self.m.nums(r, "arm_tail", b.tail.to_array());
			self.m.nums(r, "arm_mat", rest.to_cols_array());
			self.m.num(r, "arm_roll", b.roll);
			self.m.num(r, "length", b.length());
			for (f, v) in [("dist", b.envelope_distance), ("weight", b.envelope_weight), ("rad_head", b.head_radius), ("rad_tail", b.tail_radius), ("segments", b.segments as f32)] {
				self.m.num(r, f, v);
			}
			self.m.bits(r, "flag", 16, b.connected && up.is_some());
			self.m.bits(r, "flag", 1 | 2 | 4, false);
			self.switch(r, "Bone", &[("use_deform", b.deform), ("use_inherit_rotation", b.inherit_rotation), ("use_local_location", b.local_location), ("hide", b.hidden)]);
			self.choose(r, "Bone", "inherit_scale", &b.inherit_scale);
			if b.name == a.active_bone {
				self.m.point(x, "act_bone", Some(r));
			}
		}
		for b in &list {
			for (to, kind, field) in [(&b.handle_in, "bbone_handle_type_start", "bbone_prev"), (&b.handle_out, "bbone_handle_type_end", "bbone_next")] {
				if let Some(t) = made.get(to.as_str()) {
					self.choose(made[b.name.as_str()], "Bone", kind, "absolute");
					self.m.point(made[b.name.as_str()], field, Some(*t));
				}
			}
		}
		// ---- collections
		let mut names: Vec<(&str, bool)> = a.collections.iter().map(|c| (c.name.as_str(), c.hidden)).collect();
		for b in &a.bones {
			if !b.collection.is_empty() && !names.iter().any(|n| n.0 == b.collection) {
				names.push((&b.collection, false));
			}
		}
		let mut l = Vec::new();
		for (name, hidden) in names {
			let c = self.m.fresh(x, "BoneCollection", 1);
			self.m.text(c, "name", name);
			self.m.num(c, "flags", if hidden { 10 } else { 11 });
			for b in list.iter().filter(|b| b.collection == name) {
				let k = self.m.fresh(x, "BoneCollectionMember", 1);
				self.m.point(k, "bone", Some(made[b.name.as_str()]));
				self.m.push(c, "bones", k);
			}
			self.m.push(x, "collections", c);
			l.push(Some(c));
		}
		self.m.point_all(x, "collection_array", &l);
		self.m.num(x, "collection_array_num", l.len() as f64);
		self.m.num(x, "collection_root_count", l.len() as f64);
	}
	fn lattice(&mut self, x: Ref, l: &Lattice) {
		let n = l.dims();
		for (a, (n, side)) in ["u", "v", "w"].iter().zip(n.iter().zip(l.extent.to_array())) {
			let step = if *n > 1 { side / (n - 1) as f32 } else { 0.0 };
			self.m.num(x, &format!("pnts{a}"), *n as f64);
			self.m.num(x, &format!("opnts{a}"), *n as f64);
			self.m.num(x, &format!("d{a}"), step);
			self.m.num(x, &format!("f{a}"), if *n > 1 { -side * 0.5 } else { 0.0 });
			self.choose(x, "Lattice", &format!("interpolation_type_{a}"), &format!("key_{}", l.interpolation));
		}
		let all = n[0] * n[1] * n[2];
		let at = |i: usize| l.points.get(i).copied().filter(|_| l.points.len() == all).unwrap_or_else(|| l.rest_point(i % n[0], i / n[0] % n[1], i / n[0] / n[1]));
		let b: Vec<u8> = (0..all).flat_map(|i| point(&CurvePoint { co: at(i), radius: 0.0, ..Default::default() })).collect();
		let p = self.m.fresh(x, "BPoint", all);
		self.m.fill(p, &b);
		self.m.point(x, "def", Some(p));
	}
	fn hair(&mut self, x: Ref, h: &Hair) {
		let (n, rows) = (h.points.len(), h.offsets.len().saturating_sub(1));
		self.m.num(x, "geometry.point_size", n as f64);
		self.m.num(x, "geometry.curve_size", rows as f64);
		if rows > 0 {
			self.m.raw(x, "geometry.curve_offsets", bytemuck::cast_slice(&h.offsets).to_vec());
		}
		let radii: Vec<f32> = if h.radii.len() == n {
			h.radii.to_vec()
		} else {
			h.offsets.windows(2).flat_map(|w| (w[0]..w[1]).map(move |i| h.root_radius + (h.tip_radius - h.root_radius) * (i - w[0]) as f32 / (w[1] - w[0]).max(2).saturating_sub(1) as f32)).collect()
		};
		let mut l = vec![Layer("position".into(), 7, 0, bytemuck::cast_slice(&h.points).to_vec(), n), Layer("radius".into(), 5, 0, floats(&radii), n)];
		if h.roots.len() == rows && rows > 0 {
			l.push(Layer("surface_uv_coordinate".into(), 6, 4, bytemuck::cast_slice(&h.roots).to_vec(), rows));
		}
		self.attributes(x, "geometry.attribute_storage", l);
		let on = self.give_id(h.surface);
		self.m.point(x, "surface", on);
		let uv = self.doc.objects.get(h.surface).and_then(|o| o.data_id::<Mesh>()).and_then(|m| self.doc.meshes.get(m)).map(|m| m.active_uv.clone());
		if let Some(uv) = uv.filter(|u| !u.is_empty()) {
			self.m.text(x, "surface_uv_map", &uv);
		}
	}
	fn volume(&mut self, x: Ref, v: &Volume) {
		self.m.num(x, "render.step_size", v.step_size);
		self.m.text(x, "velocity_grid", &v.velocity_grid);
		self.m.num(x, "velocity_unit", (v.velocity_unit == VelocityUnit::Second) as u8);
		self.m.num(x, "velocity_scale", v.velocity_scale);
		self.m.num(x, "frame_start", v.frame_start);
		self.m.num(x, "frame_offset", v.frame_offset);
		self.m.num(x, "sequence_mode", match v.sequence_mode { SequenceMode::Clip => 0, SequenceMode::Extend => 1, SequenceMode::Repeat => 2, SequenceMode::PingPong => 3 });
		if v.grids.is_empty() {
			// ### stands for the number here, there it is that of the first file
			let row = v.path.contains('#');
			let n = v.path.chars().filter(|c| *c == '#').count();
			let p = if row { v.path.replacen(&"#".repeat(n), &format!("{:0n$}", v.frame_offset.max(0) + 1), 1) } else { v.path.clone() };
			let p = self.there(&p);
			self.m.text(x, "filepath", &p);
			self.m.num(x, "is_sequence", row as u8);
			self.m.num(x, "frame_duration", v.frame_duration);
			return;
		}
		self.m.num(x, "is_sequence", 0);
		let l: Vec<(&str, &r3d_core::Grid)> = v.grids.iter().map(|(n, g)| (n.as_str(), g)).collect();
		match crate::vdb::write(&l, &crate::vdb::Settings { half: false, zip: true }) {
			Ok(b) => {
				let p = self.pack(x, b);
				self.m.point(x, "packedfile", Some(p));
				self.m.text(x, "filepath", &format!("//{}.vdb", v.name));
			}
			Err(e) => self.note(format!("volume {}: {e:#}", v.name)),
		}
	}
	fn speaker(&mut self, x: Ref, s: &Sound) {
		for (f, v) in [("volume", s.volume), ("volume_max", 1.0), ("volume_min", 0.0), ("pitch", s.pitch), ("distance_reference", s.distance), ("distance_max", s.max_distance), ("attenuation", s.falloff), ("cone_angle_inner", s.cone_inner.to_degrees()), ("cone_angle_outer", s.cone_outer.to_degrees()), ("cone_volume_outer", s.cone_volume)] {
			self.m.num(x, f, v);
		}
		self.m.bits(x, "flag", 2, s.mute);
		if s.path.is_empty() {
			if !s.samples.is_empty() {
				self.note(format!("{}: a sound without a file is left out", s.name));
			}
			return;
		}
		let b = self.m.datablock("SO", "bSound");
		let name = Path::new(&s.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
		self.title(b, "SO", &name);
		let p = self.there(&s.path);
		self.m.text(b, "name", &p);
		self.m.num(b, "audio_channels", s.channels.max(1));
		self.m.num(b, "samplerate", s.sample_rate.max(1));
		self.m.point(x, "sound", Some(b));
	}

	// ---- lights and cameras
	fn light(&mut self, x: Ref, l: &Light, of: DataRef) {
		let ty = format!("Light{}", Self::light_like(l));
		let mut power = l.power;
		if l.kind == LightKind::Card {
			let area = l.size_x * l.size_y * if l.shape == AreaShape::Disk { std::f32::consts::FRAC_PI_4 } else { 1.0 };
			power *= std::f32::consts::PI * area;
			self.note(format!("{}: a card is an area light in the file, with hard edges and the same light everywhere", l.name));
		}
		self.m.nums(x, "r", l.color.to_array());
		for (f, v) in [("energy_new", power), ("energy", power), ("exposure", l.exposure), ("radius", l.radius), ("temperature", l.temperature), ("diff_fac", l.diffuse_factor), ("spec_fac", l.specular_factor), ("volume_fac", l.volume_factor)] {
			self.m.num(x, f, v);
		}
		self.switch(x, &ty, &[("use_temperature", l.use_temperature), ("use_shadow", l.cast_shadow), ("normalize", true)]);
		match l.kind {
			LightKind::Sun => self.m.num(x, "sun_angle", l.angle),
			LightKind::Point => self.switch(x, &ty, &[("use_soft_falloff", l.soft_falloff)]),
			LightKind::Spot => {
				self.switch(x, &ty, &[("use_soft_falloff", l.soft_falloff)]);
				self.m.num(x, "spotsize", l.spot_size);
				self.m.num(x, "spotblend", l.spot_blend);
			}
			LightKind::Area | LightKind::Card => {
				let same = l.size_x == l.size_y && !self.moved(of, "size_x") && !self.moved(of, "size_y");
				self.choose(x, &ty, "shape", match (l.shape, same) { (AreaShape::Rectangle, true) => "square", (AreaShape::Rectangle, _) => "rectangle", (_, true) => "disk", _ => "ellipse" });
				self.m.num(x, "area_size", l.size_x);
				self.m.num(x, "area_sizey", l.size_y);
				self.m.num(x, "area_spread", l.spread);
			}
		}
		if l.portal {
			self.cycles(x, &[("is_portal", Value::Bool(true))]);
		}
		if l.nodes.by_kind("output_light").is_some_and(|o| l.nodes.input_link(o.id, "Surface").is_some()) {
			self.m.num(x, "use_nodes", 1);
			self.shader(x, &l.nodes, of);
		}
	}
	fn camera(&mut self, x: Ref, c: &Camera) {
		let mut d = c.dof.clone();
		if c.orbit.enabled {
			let l = c.lens_at(glam::Mat4::IDENTITY, 1.0, None);
			(d.distance, d.object, d.enabled) = (l.focus, Id::NONE, l.aperture > 0.0);
			d.fstop = c.lens * 1e-3 / (2.0 * l.aperture.max(1e-9));
		}
		for (f, v) in [("lens", c.lens), ("sensor_x", c.sensor_width), ("sensor_y", c.sensor_height), ("ortho_scale", c.ortho_scale), ("shiftx", c.shift.x), ("shifty", c.shift.y), ("clipsta", c.clip_start), ("clipend", c.clip_end), ("fisheye_fov", c.fisheye_fov), ("passepartalpha", c.passepartout_alpha), ("drawsize", c.display_size), ("dof.focus_distance", d.distance), ("dof.aperture_fstop", d.fstop), ("dof.aperture_blades", d.blades as f32), ("dof.aperture_rotation", d.rotation), ("dof.aperture_ratio", d.ratio)] {
			self.m.num(x, f, v);
		}
		self.choose(x, "Camera", "type", match c.kind { CameraKind::Perspective => "persp", CameraKind::Orthographic => "ortho", CameraKind::Panoramic => "pano" });
		self.choose(x, "Camera", "sensor_fit", &super::word(&c.sensor_fit));
		let pano = match c.pano {
			PanoKind::Fisheye | PanoKind::FisheyeFull => "fisheye_equidistant",
			PanoKind::FisheyeLens => "fisheye_equisolid",
			PanoKind::MirrorBall => "mirrorball",
			PanoKind::Equirectangular | PanoKind::CubeMap => "equirectangular",
		};
		self.choose(x, "Camera", "panorama_type", pano);
		if c.kind == CameraKind::Panoramic && c.pano == PanoKind::FisheyeLens {
			self.m.num(x, "fisheye_lens", c.lens);
		}
		if c.kind == CameraKind::Panoramic && c.pano == PanoKind::CubeMap {
			self.note(format!("{}: a cube map has no counterpart in the file, the camera is equirectangular there", c.name));
		}
		self.switch(x, "Camera", &[("show_passepartout", c.show_passepartout), ("show_composition_thirds", c.show_thirds), ("show_composition_center", c.show_center), ("show_safe_areas", c.show_safe_areas)]);
		self.set(x, "CameraDOFSettings", "use_dof", Got::Bool(d.enabled));
		let at = self.give_id(d.object);
		self.m.point(x, "dof.focus_object", at);
		if let Some(i) = self.give_id(c.background_image) {
			let b = self.m.fresh(x, "CameraBGImage", 1);
			self.m.point(b, "ima", Some(i));
			for (f, v) in [("iuser.flag", 1.0), ("cuser.framenr", 1.0), ("scale", 1.0), ("alpha", c.background_alpha), ("flag", if c.background_front { 562.0 } else { 546.0 })] {
				self.m.num(b, f, v);
			}
			self.m.push(x, "bg_images", b);
			self.set(x, "Camera", "show_background_images", Got::Bool(true));
		}
	}

	// ---- pictures, materials, worlds
	fn image(&mut self, x: Ref, i: &Image) {
		self.m.text(x, "colorspace_settings.name", match i.color_space { ColorSpace::Srgb => "sRGB", ColorSpace::Linear => "Linear Rec.709", ColorSpace::Data => "Non-Color", ColorSpace::Acescg => "ACEScg" });
		self.choose(x, "Image", "alpha_mode", if i.premultiplied { "premul" } else { "straight" });
		if i.source == ImageSource::Generated && matches!(i.pixels, Pixels::None) {
			let t = self.m.list(x, "tiles")[0];
			for r in [x, t] {
				self.m.num(r, "gen_x", i.width.max(1));
				self.m.num(r, "gen_y", i.height.max(1));
				self.m.nums(r, "gen_color", i.generated_color.to_array());
			}
			return;
		}
		let on = !i.path.is_empty() && Path::new(&i.path).is_file();
		let film = matches!(i.source, ImageSource::Sequence | ImageSource::Movie);
		self.choose(x, "Image", "source", match i.source { ImageSource::Sequence => "sequence", ImageSource::Movie => "movie", _ => "file" });
		let p = self.there(&i.path);
		self.m.text(x, "name", &p);
		if film || on && !i.packed && !i.dirty {
			return;
		}
		// the file as it is, as long as nobody has painted on it
		let b = std::fs::read(&i.path).ok().filter(|_| on && !i.dirty).map(Ok).unwrap_or_else(|| match &i.pixels {
			Pixels::F32(b) => exr(i.width as usize, i.height as usize, b),
			Pixels::None if i.source != ImageSource::Generated => Err(anyhow::anyhow!("its file was not found")),
			_ => common::pixels(i).and_then(|(w, h, b)| common::png(w, h, &b)),
		});
		match b {
			Ok(b) => {
				let f = self.pack(x, b);
				let l = self.m.fresh(x, "ImagePackedFile", 1);
				self.m.point(l, "packedfile", Some(f));
				self.m.num(l, "tile_number", 1001);
				let end = if matches!(i.pixels, Pixels::F32(_)) { "exr" } else { "png" };
				let p = if i.path.is_empty() { format!("//{}.{end}", i.name.trim_end_matches(&format!(".{end}"))) } else { p };
				self.m.text(l, "filepath", &p);
				self.m.text(x, "name", &p);
				self.m.push(x, "packedfiles", l);
			}
			Err(e) => self.note(format!("picture {}: {e:#}", i.name)),
		}
	}
	fn material(&mut self, x: Ref, m: &Material, of: DataRef) {
		self.m.nums(x, "r", m.viewport_color.to_array());
		self.m.num(x, "metallic", m.viewport_metallic);
		self.m.num(x, "roughness", m.viewport_roughness);
		self.m.num(x, "index", m.pass_index);
		self.m.num(x, "alpha_threshold", m.alpha_clip);
		self.set(x, "Material", "use_backface_culling", Got::Bool(m.backface_culling));
		self.choose(x, "Material", "displacement_method", match m.displacement { DisplacementMode::Bump => "bump", DisplacementMode::Displacement => "displacement", DisplacementMode::Both => "both" });
		self.choose(x, "Material", "surface_render_method", if m.alpha_mode == AlphaMode::Blend { "blended" } else { "dithered" });
		self.m.num(x, "use_nodes", 1);
		self.shader(x, &m.nodes, of);
	}
	fn world(&mut self, x: Ref, w: &World, of: DataRef) {
		self.m.nums(x, "horr", (w.color * w.strength).to_array());
		self.m.num(x, "mistype", match w.mist_falloff { MistFalloff::Quadratic => 0, MistFalloff::Linear => 1, MistFalloff::InverseQuadratic => 2 });
		for (f, v) in [("miststa", w.mist_start), ("mistdist", w.mist_depth), ("aodist", w.ao_distance)] {
			self.m.num(x, f, v);
		}
		if !w.light_group.is_empty() {
			let g = self.m.fresh(x, "LightgroupMembership", 1);
			self.m.text(g, "name", &w.light_group);
			self.m.point(x, "lightgroup", Some(g));
		}
		if w.use_backdrop {
			self.note(format!("{}: the backdrop that only the camera sees is left out", w.name));
		}
		self.m.num(x, "use_nodes", 1);
		let t = self.sky(w);
		self.shader(x, &t, of);
	}
	/// The nodes of a world; without any they are made from its settings.
	fn sky(&mut self, w: &World) -> r3d_core::NodeTree {
		use r3d_core::WorldKind as K;
		use serde_json::json;
		if has_sky(w) {
			return w.nodes.clone();
		}
		let c = |c: Vec3| json!([c.x, c.y, c.z, 1.0]);
		let mut nodes = vec![json!({"name": "Background", "kind": "background", "inputs": {"Strength": w.strength}}), json!({"name": "World Output", "kind": "output_world"})];
		let mut links = vec!["Background -> World Output.Surface"];
		match w.kind {
			K::Color | K::Nodes => nodes[0]["inputs"]["Color"] = c(w.color),
			K::Hdri => {
				nodes.push(json!({"name": "Coordinates", "kind": "tex_coord"}));
				// turning the directions and turning the picture are opposites
				nodes.push(json!({"name": "Turn", "kind": "mapping", "inputs": {"Rotation": [0.0, 0.0, -w.rotation]}}));
				nodes.push(json!({"name": "Picture", "kind": "tex_environment"}));
				links.extend(["Coordinates.Generated -> Turn.Vector", "Turn.Vector -> Picture.Vector", "Picture.Color -> Background.Color"]);
			}
			K::Sky => {
				nodes.push(json!({"name": "Sky", "kind": "tex_sky", "params": {"model": "preetham", "sun_elevation": w.sun_elevation, "sun_rotation": w.sun_rotation, "turbidity": w.turbidity}}));
				links.push("Sky.Color -> Background.Color");
				self.note(format!("{}: the sky has another brightness there, and its sun is a light of its own", w.name));
			}
			K::Studio => {
				for (name, kind, inputs) in [("Coordinates", "tex_coord", json!({})), ("Height", "separate_xyz", json!({})), ("Depth", "math", json!({"B": -1.0}))] {
					nodes.push(json!({"name": name, "kind": kind, "inputs": inputs}));
				}
				nodes[4]["params"] = json!({"operation": "multiply"});
				for (name, to) in [("Up", 1.0), ("Down", 0.5)] {
					nodes.push(json!({"name": name, "kind": "map_range", "params": {"interpolation": "smoothstep"}, "inputs": {"From Max": to}}));
				}
				nodes.push(json!({"name": "Upper", "kind": "mix", "inputs": {"A": c(w.side), "B": c(w.top)}}));
				nodes.push(json!({"name": "Lower", "kind": "mix", "inputs": {"B": c(w.low)}}));
				links.extend(["Coordinates.Generated -> Height.Vector", "Height.Z -> Depth.A", "Height.Z -> Up.Value", "Depth.Value -> Down.Value", "Up.Result -> Upper.Fac", "Down.Result -> Lower.Fac", "Upper.Result -> Lower.A", "Lower.Result -> Background.Color"]);
			}
		}
		if w.fog_density > 0.0 {
			nodes.push(json!({"name": "Haze", "kind": "volume_scatter", "inputs": {"Color": c(w.fog_color), "Density": w.fog_density, "Anisotropy": w.fog_anisotropy}}));
			links.push("Haze.Volume -> World Output.Volume");
		}
		let mut t = r3d_core::NodeTree::new(TreeKind::Shader);
		if let Err(e) = r3d_nodes::graph::build(self.doc, &mut t, &json!({"nodes": nodes, "links": links}), Default::default()) {
			self.note(format!("{}: {e:#}", w.name));
		}
		if let Some(id) = t.find("Picture").map(|n| n.id) {
			t.node_mut(id).unwrap().params.insert("image".into(), Value::Ref(w.image.into()));
		}
		t
	}
}
/// Do nodes of its own make the light of a world?
pub fn has_sky(w: &World) -> bool {
	w.nodes.by_kind("output_world").is_some_and(|o| ["Surface", "Volume"].iter().any(|s| w.nodes.input_link(o.id, s).is_some()))
}
/// A picture with light in it, all its bits kept.
fn exr(w: usize, h: usize, px: &[f32]) -> anyhow::Result<Vec<u8>> {
	use exr::prelude::*;
	let mut b = std::io::Cursor::new(Vec::new());
	let at = |p: Vec2<usize>| -> (f32, f32, f32, f32) {
		let i = (p.y() * w + p.x()) * 4;
		px.get(i..i + 4).map_or((0.0, 0.0, 0.0, 1.0), |c| (c[0], c[1], c[2], c[3]))
	};
	Image::from_encoded_channels((w, h), Encoding::SMALL_LOSSLESS, SpecificChannels::rgba(at)).write().to_buffered(&mut b)?;
	Ok(b.into_inner())
}

#[cfg(test)]
mod tests {
	#[test]
	fn knots_as_measured() {
		let k = |n, k, how: &str| super::knots(n, k, how.contains('c'), how.contains('e'), how.contains('b')).map(|k| k.iter().map(|k| (*k as u8 + b'0') as char).collect::<String>());
		for (n, o, how, want) in [(4, 3, "", "0123456"), (3, 3, "c", "01234567"), (4, 4, "e", "00001111"), (4, 2, "eb", "001233"), (4, 3, "eb", "0001111"), (5, 4, "b", "001112223"), (4, 3, "ce", "011234456"), (4, 4, "ce", "01112333455"), (4, 3, "ceb", "011223344"), (6, 4, "cb", "0011122233344")] {
			assert_eq!(k(n, o, how).as_deref(), Some(want), "{n} {o} {how}");
		}
		assert_eq!([k(3, 3, "b"), k(4, 4, "cb"), k(3, 3, "ceb")], [None, None, None]);
	}
}
