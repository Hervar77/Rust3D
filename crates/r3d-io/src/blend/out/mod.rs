//! Writes .blend files: the reader the other way round. Every datablock begins as a copy of one nobody has touched (see make.rs), so
//! what is not known here has the value it always has. What has no place in the file is told.
mod data;
mod ink;
mod motion;
mod nodes;

use super::file::At;
use super::make::{Make, Ref};
use super::rna::{self, Got};
use super::{choice, kind_here, place_of};
use anyhow::Result;
use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::{Armature, Collection, DataKind, DataRef, Document, Id, InstanceKind, Light, LightKind, Modifier, Object, PropMap, Reflect, RotationMode, Scene, UnitSystem, Value};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;

pub struct Settings {
	pub selected: bool,
	pub animation: bool,
	pub lights: bool,
	pub cameras: bool,
}
pub struct Report {
	pub objects: usize,
	pub notes: Vec<String>,
}
pub(super) struct Out<'a> {
	doc: &'a Document,
	/// where the file will be
	dir: std::path::PathBuf,
	m: Make,
	at: FxHashMap<DataRef, Ref>,
	/// datablocks in the order they were asked for, and how many of them are done
	order: Vec<DataRef>,
	filled: usize,
	names: FxHashSet<String>,
	/// slots for materials: an object and its data have the same number
	slots: FxHashMap<DataRef, usize>,
	/// shape keys and node trees are datablocks of their own there
	keys: FxHashMap<DataRef, Ref>,
	trees: FxHashMap<DataRef, Ref>,
	/// nodes, their inputs and settings: what a path of the file calls them
	sockets: nodes::Sockets,
	font: Option<Ref>,
	/// colours of materials as drawings use them
	inks: FxHashMap<Id<r3d_core::Material>, ink::Ink>,
	acts: motion::Acts,
	/// not everything of the scene is written
	only: bool,
	/// numbers modifiers are told apart by
	numbers: i64,
	lost: super::trees::Lost,
	notes: Vec<String>,
	noted: FxHashSet<String>,
}

pub fn write(doc: &Document, path: &Path, set: &Settings) -> Result<Report> {
	let mut slots: FxHashMap<DataRef, usize> = FxHashMap::default();
	for (_, o) in doc.objects.iter() {
		if let Some(d) = o.data {
			let n = slots.entry(d).or_insert_with(|| data::materials(doc, d).len());
			*n = (*n).max(o.material_slots.len());
		}
	}
	let mut o = Out { doc, dir: path.parent().unwrap_or(Path::new("")).to_path_buf(), m: Make::new(), at: Default::default(), order: vec![], filled: 0, names: Default::default(), slots, keys: Default::default(), trees: Default::default(), sockets: Default::default(), font: None, inks: Default::default(), acts: Default::default(), only: set.selected || !set.lights || !set.cameras, numbers: 1, lost: Default::default(), notes: vec![], noted: Default::default() };
	let objects = o.scene(set);
	o.fill();
	if !set.selected {
		// what nothing uses stays because somebody asks for it
		let l: Vec<DataRef> = [DataKind::Material, DataKind::NodeGroup, DataKind::World, DataKind::Collection].into_iter().flat_map(|k| doc.refs(k)).collect();
		let roots: Vec<DataRef> = doc.scenes.iter().map(|s| s.1.collection.into()).collect();
		for r in l.into_iter().filter(|r| !roots.contains(r)) {
			if !o.at.contains_key(&r)
				&& let Some(x) = o.give(r)
			{
				o.m.bits(x, "id.flag", FAKE_USER, true);
			}
		}
		o.fill();
	}
	if set.animation {
		let mut i = 0;
		// motion may ask for more
		while let Some(r) = o.order.get(i).copied() {
			o.anim(r);
			o.fill();
			i += 1;
		}
	}
	if doc.scenes.len() > 1 {
		o.note("only the scene that is open is in the file");
	}
	let mut notes = o.notes;
	notes.extend(o.lost.notes());
	let wrong = std::mem::take(&mut o.m.wrong);
	if !wrong.is_empty() {
		notes.push(format!("a mistake of the program: there are no fields {}", wrong.join(", ")));
	}
	o.m.write(path)?;
	Ok(Report { objects, notes })
}
const FAKE_USER: i64 = 512;

/// Word of a plain enum.
fn word(e: &impl Reflect) -> String {
	match e.value() {
		Value::Str(s) => s,
		_ => String::new(),
	}
}
fn wxyz(q: Quat) -> [f32; 4] {
	[q.w, q.x, q.y, q.z]
}
fn quat_of(e: Vec3) -> Quat {
	Quat::from_euler(EulerRot::ZYX, e.z, e.y, e.x)
}

impl<'a> Out<'a> {
	fn note(&mut self, s: impl Into<String>) {
		let s = s.into();
		if self.noted.insert(s.clone()) {
			self.notes.push(s);
		}
	}
	/// A new datablock like the one called `like` in the file with one of everything.
	fn copy(&mut self, code: &str, like: &str, name: &str, leave: &[&str]) -> Ref {
		let a = self.m.base.ids(code).find(|a| a.id() == like).unwrap_or_else(|| panic!("the base has no {code} {like}"));
		let r = self.m.copy(&a, None, leave);
		self.title(r, code, name);
		r
	}
	/// No two of a kind have the same name.
	fn title(&mut self, r: Ref, code: &str, name: &str) {
		let mut end = name.len().min(240);
		while !name.is_char_boundary(end) {
			end -= 1;
		}
		let name = if end == 0 { "Unnamed" } else { &name[..end] };
		let full = (0..).map(|i| if i == 0 { format!("{code}{name}") } else { format!("{code}{name}.{i:03}") }).find(|n| !self.names.contains(n)).unwrap();
		self.m.text(r, "id.name", &full);
		self.names.insert(full);
	}
	/// The datablock of something; it is made when it is asked for the first time and gets its content later.
	pub fn give(&mut self, r: DataRef) -> Option<Ref> {
		if let Some(x) = self.at.get(&r) {
			return Some(*x);
		}
		let name = self.doc.name_of(r)?.to_string();
		let x = self.start(r, &name)?;
		self.at.insert(r, x);
		self.order.push(r);
		Some(x)
	}
	fn give_id<T: r3d_core::Datablock>(&mut self, id: Id<T>) -> Option<Ref> {
		if id == Id::NONE { None } else { self.give(id.into()) }
	}
	fn fill(&mut self) {
		while let Some(r) = self.order.get(self.filled).copied() {
			self.filled += 1;
			let x = self.at[&r];
			match r.kind {
				DataKind::Object => self.object(x, r.id().unwrap()),
				DataKind::Collection => {
					let c = self.doc.collections.get(r.id().unwrap()).unwrap();
					self.collection(x, c, None);
				}
				DataKind::Scene => {}
				_ => self.content(x, r),
			}
		}
	}

	// ---- properties by the names of the table
	/// False: there is no such word.
	fn set(&mut self, r: Ref, ty: &str, prop: &str, v: Got) -> bool {
		let Some(w) = rna::table().get(ty).and_then(|t| t.props.get(prop)) else {
			self.m.wrong.push(format!("{ty}.{prop}"));
			return false;
		};
		self.m.put(r, w, &v)
	}
	fn switch(&mut self, r: Ref, ty: &str, l: &[(&str, bool)]) {
		for (p, v) in l {
			self.set(r, ty, p, Got::Bool(*v));
		}
	}
	fn choose(&mut self, r: Ref, ty: &str, prop: &str, word: &str) -> bool {
		self.set(r, ty, prop, Got::Word(word.into()))
	}

	// ---- scene
	fn scene(&mut self, set: &Settings) -> usize {
		let s = self.doc.active_scene();
		let me: Id<Scene> = self.doc.scene;
		let kept = |o: &Object| (!set.selected || o.selected) && match o.data.map(|d| d.kind) { Some(DataKind::Light) => set.lights, Some(DataKind::Camera) => set.cameras, _ => true };
		let objects: Vec<Id<Object>> = self.doc.scene_objects(me).into_iter().filter(|o| self.doc.objects.get(*o).is_some_and(kept)).collect();
		let shown: FxHashSet<Id<Object>> = objects.iter().copied().collect();
		let r = self.copy("SC", "Scene", &s.name, &["ed", "markers"]);
		self.at.insert(me.into(), r);
		self.order.push(me.into());
		self.filled = self.order.len();
		let glob = self.m.base.ids("GLOB").next().unwrap();
		let glob = self.m.copy(&glob, None, &[]);
		self.m.point(glob, "curscene", Some(r));
		self.settings(r, s);

		// ---- what is in it, and how it is seen
		let view = self.m.list(r, "view_layers")[0];
		self.m.point(glob, "cur_view_layer", Some(view));
		self.m.clear(view, "object_bases");
		self.m.clear(view, "layer_collections");
		self.m.point(view, "basact", None);
		for o in &objects {
			let x = self.give_id(*o);
			let b = self.m.fresh(r, "Base", 1);
			self.m.point(b, "object", x);
			let on = self.doc.objects.get(*o).unwrap().selected;
			self.m.num(b, "flag", (BASE | on as i64) as f64);
			self.m.num(b, "flag_from_collection", BASE as f64);
			self.m.num(b, "local_view_bits", -1.0);
			self.m.num(b, "local_collections_bits", -1.0);
			self.m.push(view, "object_bases", b);
			if *o == s.active {
				self.m.point(view, "basact", Some(b));
			}
		}
		let root = self.m.part(r, "master_collection").unwrap();
		self.m.point(root, "owner_id", Some(r));
		if let Some(c) = self.doc.collections.get(s.collection) {
			self.collection(root, c, Some(&shown));
			let top = self.layer(view, root);
			self.m.point(view, "active_collection", Some(top));
			self.layers(top, c, &mut FxHashSet::default());
		}
		let mut groups: Vec<&str> = objects.iter().filter_map(|o| self.doc.objects.get(*o)).map(|o| o.light_group.as_str()).collect();
		groups.extend(self.doc.worlds.get(s.world).map(|w| w.light_group.as_str()));
		groups.sort_unstable();
		groups.dedup();
		for g in groups.into_iter().filter(|g| !g.is_empty()) {
			let x = self.m.fresh(r, "ViewLayerLightgroup", 1);
			self.m.text(x, "name", g);
			self.m.push(view, "lightgroups", x);
		}
		// ---- pictures beside the picture
		let mut words: Vec<&str> = s.render.passes.iter().flat_map(|w| w.split([' ', ','])).filter(|w| !w.is_empty() && !w.starts_with("group:")).collect();
		for (p, w) in super::comp::PASSES {
			self.set(view, "ViewLayer", &format!("use_pass_{p}"), Got::Bool(words.contains(w)));
		}
		words.retain(|w| super::comp::PASSES.iter().all(|p| p.1 != *w));
		for w in words {
			if let Some(a) = w.strip_prefix("aov:") {
				let (name, one) = a.strip_suffix(":float").map_or((a, false), |a| (a, true));
				let x = self.m.fresh(r, "ViewLayerAOV", 1);
				self.m.text(x, "name", name);
				self.m.num(x, "type", !one as i32);
				self.m.push(view, "aovs", x);
			} else if ["diffuse", "glossy", "transmission"].contains(&w) {
				for k in ["direct", "indirect", "color"] {
					self.set(view, "ViewLayer", &format!("use_pass_{w}_{k}"), Got::Bool(true));
				}
			} else {
				self.note(format!("the pass {w} is left out"));
			}
		}
		let cam = Some(s.camera).filter(|c| shown.contains(c)).and_then(|c| self.give_id(c));
		self.m.point(r, "camera", cam);
		let w = if set.selected { None } else { self.give_id(s.world) };
		self.m.point(r, "world", w);
		for k in &s.markers {
			let x = self.m.fresh(r, "TimeMarker", 1);
			self.m.text(x, "name", &k.name);
			self.m.num(x, "frame", k.frame.round());
			let cam = Some(k.camera).filter(|c| shown.contains(c)).and_then(|c| self.give_id(c));
			self.m.point(x, "camera", cam);
			self.m.push(r, "markers", x);
		}
		// (every scene here has a field for its author)
		let own: PropMap = s.props.iter().filter(|(k, v)| *k != "author" || !matches!(v, Value::Str(s) if s.is_empty())).map(|(k, v)| (k.clone(), v.clone())).collect();
		self.props(r, "id.properties", &own);
		objects.len()
	}
	fn collection(&mut self, r: Ref, c: &Collection, only: Option<&FxHashSet<Id<Object>>>) {
		self.switch(r, "Collection", &[("hide_viewport", c.hide_viewport), ("hide_render", c.hide_render), ("hide_select", c.hide_select)]);
		self.choose(r, "Collection", "color_tag", &if (1..=8).contains(&c.color_tag) { format!("color_0{}", c.color_tag) } else { "none".into() });
		self.m.nums(r, "dupli_ofs", c.instance_offset.to_array());
		self.props(r, "id.properties", &c.props);
		for o in &c.objects {
			// (a collection that is not in the scene has what belongs to it)
			let known = only.map_or_else(|| self.at.contains_key(&(*o).into()) || !self.selecting(), |l| l.contains(o));
			if known && let Some(x) = self.give_id(*o) {
				let l = self.m.fresh(r, "CollectionObject", 1);
				self.m.point(l, "ob", Some(x));
				self.m.push(r, "gobject", l);
			}
		}
		for k in &c.children {
			if let Some(x) = self.give_id(*k) {
				let l = self.m.fresh(r, "CollectionChild", 1);
				self.m.point(l, "collection", Some(x));
				self.m.push(r, "children", l);
			}
		}
	}
	fn layer(&mut self, into: Ref, c: Ref) -> Ref {
		let l = self.m.fresh(into, "LayerCollection", 1);
		self.m.point(l, "collection", Some(c));
		self.m.num(l, "local_collections_bits", -1.0);
		self.m.push(into, "layer_collections", l);
		l
	}
	/// Every collection stands in the view layer again.
	fn layers(&mut self, into: Ref, c: &Collection, seen: &mut FxHashSet<Id<Collection>>) {
		for k in &c.children {
			let (Some(x), Some(c)) = (self.give_id(*k), self.doc.collections.get(*k)) else { continue };
			if seen.insert(*k) {
				let l = self.layer(into, x);
				self.layers(l, c, seen);
				seen.remove(k);
			}
		}
	}

	/// Settings of the path tracer are properties of a group with its name.
	fn cycles(&mut self, r: Ref, l: &[(&str, Value)]) {
		let p = match self.m.part(r, "id.system_properties") {
			Some(p) => p,
			None => {
				let p = self.m.fresh(r, "IDProperty", 1);
				self.m.num(p, "type", 6);
				self.m.point(r, "id.system_properties", Some(p));
				p
			}
		};
		let g = match self.m.list(p, "data.group").into_iter().find(|g| self.m.text_of(*g, "name") == "cycles") {
			Some(g) => g,
			None => {
				let g = self.prop(r, "cycles", &Value::Map(Default::default())).unwrap();
				self.join(p, g);
				g
			}
		};
		for (k, v) in l {
			if let Some(x) = self.prop(r, k, v) {
				self.join(g, x);
			}
		}
	}
	fn settings(&mut self, r: Ref, s: &Scene) {
		let x = &s.render;
		self.m.num(r, "r.sfra", s.frame_start);
		self.m.num(r, "r.efra", s.frame_end);
		self.m.num(r, "r.cfra", s.frame.round());
		self.m.num(r, "r.frame_step", s.frame_step);
		if s.use_preview_range {
			self.m.bits(r, "r.flag", 1, true);
			self.m.num(r, "r.psfra", s.preview_start);
			self.m.num(r, "r.pefra", s.preview_end);
		}
		// 23.976 is 24 / 1.001
		let whole = [(s.fps.round(), 1.0), ((s.fps * 1.001).round(), 1.001)].into_iter().find(|(n, b)| (n / b - s.fps).abs() < 1e-3).unwrap_or((s.fps.ceil(), s.fps.ceil() / s.fps));
		self.m.num(r, "r.frs_sec", whole.0);
		self.m.num(r, "r.frs_sec_base", whole.1);
		self.m.num(r, "unit.scale_length", s.unit_scale);
		self.choose(r, "UnitSettings", "system", match s.units { UnitSystem::None => "none", UnitSystem::Imperial => "imperial", _ => "metric" });
		self.m.nums(r, "physics_settings.gravity", s.gravity.to_array());
		self.m.num(r, "audio.speed_of_sound", s.speed_of_sound);
		self.m.num(r, "audio.doppler_factor", s.doppler);
		self.m.num(r, "audio.volume", s.volume);
		self.m.num(r, "r.xsch", x.width);
		self.m.num(r, "r.ysch", x.height);
		self.m.num(r, "r.size", x.scale);
		self.switch(r, "RenderSettings", &[("use_border", x.use_region), ("use_crop_to_border", x.crop_to_region), ("film_transparent", x.transparent), ("use_motion_blur", x.motion_blur)]);
		for (f, v) in [("xmin", x.region.x), ("ymax", 1.0 - x.region.y), ("xmax", x.region.z), ("ymin", 1.0 - x.region.w)] {
			self.m.num(r, &format!("r.border.{f}"), v);
		}
		self.m.num(r, "r.blurfac", x.shutter);
		// the name of the fast renderer is in the file already; that of the plain one is made the same way
		let fast = self.m.text_of(r, "r.engine");
		self.m.text(r, "r.engine", &match x.engine { r3d_core::Engine::Realtime => fast, r3d_core::Engine::Solid => format!("{}_WORKBENCH", fast.split('_').next().unwrap_or_default()), _ => "CYCLES".into() });
		let filter = match x.filter { r3d_core::PixelFilter::Box => 0, r3d_core::PixelFilter::Gaussian => 1, _ => 2 };
		let int = |v: i32| Value::Int(v as i64);
		self.cycles(r, &[
			("samples", int(x.samples)),
			("preview_samples", int(x.preview_samples)),
			("max_bounces", int(x.max_bounces)),
			("diffuse_bounces", int(x.diffuse_bounces)),
			("glossy_bounces", int(x.glossy_bounces)),
			("transmission_bounces", int(x.transmission_bounces)),
			("volume_bounces", int(x.volume_bounces)),
			("seed", int(x.seed)),
			("use_denoising", Value::Bool(x.denoise)),
			("sample_clamp_direct", Value::Float(x.clamp_direct as f64)),
			("sample_clamp_indirect", Value::Float(x.clamp_indirect as f64)),
			("blur_glossy", Value::Float(x.filter_glossy as f64)),
			("pixel_filter_type", Value::Int(filter)),
			("filter_width", Value::Float(x.filter_width as f64)),
			("use_adaptive_sampling", Value::Bool(x.noise_threshold > 0.0)),
			("adaptive_threshold", Value::Float(x.noise_threshold as f64)),
		]);
		// ---- colours
		use r3d_core::{DisplaySpace as D, GradeLook as L, ViewTransform as V};
		let g = &s.grade;
		let view = match g.view { V::Agx | V::Film => "AgX", V::Filmic => "Filmic", V::Standard => "Standard", V::Raw => "Raw", V::Neutral => "Khronos PBR Neutral", V::Aces2 => "ACES 2.0", V::Aces13 | V::Aces => "ACES 1.3", V::FalseColor => "False Color" };
		self.m.text(r, "view_settings.view_transform", view);
		let look = match g.look {
			L::None => "",
			L::VeryLowContrast => "Very Low Contrast",
			L::LowContrast => "Low Contrast",
			L::MediumLowContrast => "Medium Low Contrast",
			L::MediumHighContrast => "Medium High Contrast",
			L::HighContrast => "High Contrast",
			L::VeryHighContrast => "Very High Contrast",
			L::Punchy => "Punchy",
			L::Greyscale => "Greyscale",
		};
		self.m.text(r, "view_settings.look", &if look.is_empty() { "None".into() } else if g.view == V::Agx { format!("AgX - {look}") } else { look.to_string() });
		self.m.num(r, "view_settings.exposure", g.exposure);
		self.m.num(r, "view_settings.gamma", g.gamma);
		self.m.text(r, "display_settings.display_device", match g.display { D::Srgb => "sRGB", D::DisplayP3 | D::P3D65 => "Display P3", D::Rec1886 => "Rec.1886", D::Rec2020 => "Rec.2020", D::Rec2100Pq => "Rec.2100-PQ", D::Rec2100Hlg => "Rec.2100-HLG" });
		let d = r3d_core::Grade::default();
		let more = [("iris", g.iris != d.iris), ("slope", g.slope != d.slope), ("power", g.power != d.power), ("saturation", g.saturation != d.saturation), ("glow", g.glow != d.glow), ("vignette", g.vignette != d.vignette), ("tone", g.tone != d.tone), ("grain", g.grain != d.grain), ("white balance", g.white_balance), ("lut", !g.lut.is_empty())];
		let l: Vec<&str> = more.into_iter().filter(|m| m.1).map(|m| m.0).collect();
		if !l.is_empty() {
			self.note(format!("the grading of the scene is left out: {}", l.join(", ")));
		}
		if x.use_compositor && !s.compositor.nodes.is_empty() {
			self.note("the compositor of the scene is left out");
		}
		if x.use_sequencer && !s.strips.is_empty() {
			self.note("the strips of the video editor are left out");
		}
	}

	// ---- objects
	fn object(&mut self, r: Ref, id: Id<Object>) {
		let o = self.doc.objects.get(id).unwrap();
		let kind = match o.data {
			None => "empty",
			Some(d) => match d.kind {
				DataKind::Mesh => "mesh",
				DataKind::Curve if self.doc.curves.get(d.id().unwrap()).is_some_and(|c| c.text.enabled) => "font",
				DataKind::Curve => "curve",
				DataKind::Armature => "armature",
				DataKind::Light => "light",
				DataKind::Camera => "camera",
				DataKind::Sound => "speaker",
				DataKind::Volume => "volume",
				DataKind::Lattice => "lattice",
				DataKind::Hair => "curves",
				DataKind::Drawing => "greasepencil",
				DataKind::Image => "empty",
				k => {
					self.note(format!("{}: a {} has no place in the file yet, the object is an empty", o.name, k.word()));
					"empty"
				}
			},
		};
		self.choose(r, "Object", "type", kind);
		let baked = self.baked(id, o);
		let data = baked.or_else(|| o.data.filter(|d| kind != "empty" || d.kind == DataKind::Image).and_then(|d| self.give(d)));
		if baked.is_some() {
			self.choose(r, "Object", "type", "mesh");
		}
		self.m.point(r, "data", data);
		if kind == "empty" && data.is_some() {
			self.choose(r, "Object", "empty_display_type", "image");
		} else {
			self.choose(r, "Object", "empty_display_type", &word(&o.empty_shape));
		}
		// ---- where it is
		self.turned(r, o.location, o.rotation_mode, o.rotation_euler, o.rotation_quaternion, o.rotation_axis_angle, o.scale, "rot");
		self.m.nums(r, "dloc", o.delta_location.to_array());
		match o.rotation_mode {
			RotationMode::Quaternion => self.m.nums(r, "dquat", wxyz(quat_of(o.delta_rotation))),
			RotationMode::AxisAngle => {
				let (axis, a) = quat_of(o.delta_rotation).to_axis_angle();
				self.m.nums(r, "drotAxis", axis.to_array());
				self.m.num(r, "drotAngle", a);
			}
			_ => self.m.nums(r, "drot", o.delta_rotation.to_array()),
		}
		self.m.nums(r, "dscale", o.delta_scale.to_array());
		if let Some(c) = o.data.and_then(|d| d.id::<r3d_core::Camera>()).and_then(|c| self.doc.cameras.get(c)).filter(|c| c.orbit.enabled) {
			let m = c.lens_at(Mat4::IDENTITY, 1.0, None).matrix;
			let (_, q, t) = m.to_scale_rotation_translation();
			self.m.nums(r, "loc", t.to_array());
			self.m.num(r, "rotmode", 0);
			self.m.nums(r, "quat", wxyz(q));
			self.note(format!("{}: the orbit of the camera is a plain place in the file, without motion of its own", o.name));
		}
		// ---- how it is seen
		self.switch(r, "Object", &[
			("hide_viewport", o.hide_viewport),
			("hide_render", o.hide_render),
			("hide_select", o.hide_select),
			("visible_camera", o.visible_camera),
			("visible_diffuse", o.visible_diffuse),
			("visible_glossy", o.visible_glossy),
			("visible_transmission", o.visible_transmission),
			("visible_volume_scatter", o.visible_volume),
			("visible_shadow", o.visible_shadow),
			("is_holdout", o.holdout),
			("is_shadow_catcher", o.shadow_catcher),
			("show_name", o.show_name),
			("show_axis", o.show_axis),
			("show_wire", o.show_wire),
			("show_in_front", o.show_in_front),
			("show_instancer_for_viewport", o.show_instancer_viewport),
			("show_instancer_for_render", o.show_instancer_render),
			("use_instance_vertices_rotation", o.instance_align),
			("use_instance_faces_scale", o.instance_scaled),
		]);
		self.choose(r, "Object", "display_type", &word(&o.display_type));
		self.m.nums(r, "col", o.color.to_array());
		self.m.num(r, "index", o.pass_index);
		self.m.num(r, "empty_drawsize", o.empty_size);
		self.set(r, "Object", "instance_faces_scale", Got::Num(o.instance_scale as f64));
		self.m.bits(r, "transflag", match o.instance_kind { InstanceKind::None => 0, InstanceKind::Vertices => 16, InstanceKind::Faces => 512, InstanceKind::Collection => 256 }, true);
		if o.instance_kind == InstanceKind::Collection {
			let c = self.give_id(o.instance_collection);
			self.m.point(r, "dup_group", c);
		}
		if !o.light_group.is_empty() {
			let g = self.m.fresh(r, "LightgroupMembership", 1);
			self.m.text(g, "name", &o.light_group);
			self.m.point(r, "lightgroup", Some(g));
		}
		// ---- materials of its own
		let n = o.data.and_then(|d| self.slots.get(&d).copied()).unwrap_or(0);
		if n > 0 {
			let l: Vec<Option<Ref>> = (0..n).map(|i| o.material_slots.get(i).and_then(|m| self.give_id(*m))).collect();
			self.m.point_all(r, "mat", &l);
			self.m.raw(r, "matbits", l.iter().map(|m| m.is_some() as u8).collect());
			self.m.num(r, "totcol", n as f64);
			self.m.num(r, "actcol", (o.active_material as usize).min(n - 1) as f64 + 1.0);
		}
		// ---- parent
		if let Some(p) = self.give_id(o.parent) {
			self.m.point(r, "parent", Some(p));
			let mut inv = o.parent_inverse;
			if !o.parent_bone.is_empty() {
				self.choose(r, "Object", "parent_type", "bone");
				self.m.text(r, "parsubstr", &o.parent_bone);
				// here children hang on the head of a bone, there on its tail
				let b = self.doc.objects.get(o.parent).and_then(|p| p.data_id::<Armature>()).and_then(|a| self.doc.armatures.get(a)?.bone(&o.parent_bone));
				inv = Mat4::from_translation(Vec3::NEG_Y * b.map_or(0.0, |b| b.length())) * inv;
			}
			self.m.nums(r, "parentinv", inv.to_cols_array());
		}
		// ---- pose
		if kind == "armature" {
			self.pose(r, o);
		}
		for m in o.modifiers.iter().filter(|_| baked.is_none() && kind != "greasepencil") {
			self.modifier(r, m, &o.name);
		}
		for c in &o.constraints {
			self.constraint(r, "constraints", c, &o.name);
		}
		if !o.physics.is_empty() {
			self.note(format!("{}: what it is to the simulations ({}) is left out; bake it first to keep the motion", o.name, o.physics.iter().map(|p| p.kind.as_str()).collect::<Vec<_>>().join(", ")));
		}
		self.props(r, "id.properties", &o.props);
	}
	/// The mesh with all modifiers applied, when one of them does not exist there.
	fn baked(&mut self, id: Id<Object>, o: &Object) -> Option<Ref> {
		let odd = o.modifiers.iter().find(|m| m.show_render && self.like(m).is_none() && defs::def(DefKind::Modifier, &m.kind).is_some_and(|d| d.category != "physics"))?;
		let frame = self.doc.active_scene().frame;
		let (ev, set) = (r3d_eval::Evaluator::new(), r3d_eval::Options { time: frame, render: true, aspect: 1.0, camera: Id::NONE });
		let doc = ev.at(self.doc, frame);
		let g = ev.geometry(&doc, &r3d_eval::World::new(&doc), id, &set)?;
		let m = g.mesh.as_ref().filter(|m| m.faces() > 0)?;
		self.note(format!("{}: the modifier {} ({}) has no counterpart in the file, the object is there as it looks on frame {frame}, with all modifiers applied", o.name, odd.name, odd.kind));
		let r = self.start(DataRef::from(Id::<r3d_core::Mesh>::NONE), &o.name)?;
		self.mesh(r, m, DataRef::from(Id::<r3d_core::Mesh>::NONE));
		Some(r)
	}
	/// The modifier of the same kind in the file with one of everything.
	fn like(&self, m: &Modifier) -> Option<At<'static>> {
		let kit = self.m.base.ids("OB").find(|a| a.id() == "Kit").unwrap();
		kit.list("modifiers").into_iter().find(|x| kind_here(&x.str("modifier.name")) == m.kind)
	}
	#[allow(clippy::too_many_arguments)]
	fn turned(&mut self, r: Ref, loc: Vec3, mode: RotationMode, e: Vec3, q: Quat, a: Vec4, s: Vec3, euler: &str) {
		self.m.nums(r, "loc", loc.to_array());
		self.choose(r, "Object", "rotation_mode", &word(&mode));
		self.m.nums(r, euler, e.to_array());
		self.m.nums(r, "quat", wxyz(q));
		self.m.nums(r, "rotAxis", a.truncate().to_array());
		self.m.num(r, "rotAngle", a.w);
		self.m.nums(r, "size", s.to_array());
	}
	fn pose(&mut self, r: Ref, o: &Object) {
		let Some(arm) = o.data_id::<Armature>().and_then(|a| self.doc.armatures.get(a)) else { return };
		let rig = self.m.base.ids("OB").find(|a| a.id() == "Rig").unwrap();
		let from = rig.ptr("pose").unwrap();
		let one: At = from.list("chanbase")[0];
		let pose = self.m.copy(&from, Some(r), &["chanbase"]);
		self.m.point(r, "pose", Some(pose));
		// everything that is worked out from the bones is worked out again
		self.m.bits(pose, "flag", 1, true);
		let mut made: FxHashMap<&str, Ref> = FxHashMap::default();
		let list = data::parents_first(arm);
		for (i, b) in list.iter().enumerate() {
			let c = self.m.copy(&one, Some(r), &["parent", "child", "prop"]);
			self.m.push(pose, "chanbase", c);
			made.insert(&b.name, c);
			self.m.text(c, "name", &b.name);
			self.m.num(c, "runtime.session_uid.uid_", i as f64 + 1.0);
			self.m.num(c, "runtime.bone_index", i as f64);
			let up = made.get(b.parent.as_str()).copied();
			self.m.point(c, "parent", up);
			let Some(p) = o.pose.get(&b.name) else { continue };
			self.turned(c, p.location, p.rotation_mode, p.rotation_euler, p.rotation_quaternion, p.rotation_axis_angle, p.scale, "eul");
			self.switch(c, "PoseBone", &[("lock_ik_x", p.lock_ik_x), ("lock_ik_y", p.lock_ik_y), ("lock_ik_z", p.lock_ik_z), ("use_ik_limit_x", p.ik_limit), ("use_ik_limit_y", p.ik_limit), ("use_ik_limit_z", p.ik_limit)]);
			self.m.num(c, "ikstretch", p.ik_stretch);
			self.m.nums(c, "stiffness", p.ik_stiffness.to_array());
			self.m.nums(c, "limitmin", p.ik_min.to_array());
			self.m.nums(c, "limitmax", p.ik_max.to_array());
			let shape = self.give_id(p.custom_shape);
			self.m.point(c, "custom", shape);
			for (f, v) in [("curveInX", p.bbone_curve_in.x), ("curveInY", p.bbone_curve_in.y), ("curveOutX", p.bbone_curve_out.x), ("curveOutY", p.bbone_curve_out.y), ("ease1", p.bbone_ease_in), ("ease2", p.bbone_ease_out), ("roll1", p.bbone_roll_in), ("roll2", p.bbone_roll_out)] {
				self.m.num(c, f, v);
			}
			self.m.nums(c, "scale_in", [p.bbone_scale_in, 1.0, p.bbone_scale_in]);
			self.m.nums(c, "scale_out", [p.bbone_scale_out, 1.0, p.bbone_scale_out]);
			for x in &p.constraints {
				self.constraint(c, "constraints", x, &format!("{}, bone {}", o.name, b.name));
			}
			self.props(c, "prop", &p.props);
		}
	}

	// ---- modifiers and constraints
	/// Settings by one of our definitions. `done` have been written in another way.
	fn params(&mut self, r: Ref, ty: &str, def: &Def, params: &PropMap, done: &[&str], who: &str) {
		let t = &rna::table()[ty];
		for p in def.props.iter().filter(|p| !done.contains(&p.name.as_str())) {
			let v = def.get(params, &p.name);
			let ok = match place_of(t, &p.name) {
				Some((_, w, part)) => self.value(r, w, p, part, &v),
				None => false,
			};
			if !ok && v != p.default {
				self.lost.add(format!("{} of {} has no place in the file", p.label, def.label), who);
			}
		}
	}
	/// One value into its place. False: it has none.
	fn value(&mut self, r: Ref, w: &serde_json::Value, p: &PropDef, part: Option<usize>, v: &Value) -> bool {
		if let Some(i) = part {
			let Some(v) = v.as_f64() else { return false };
			if w[1] == "B" {
				let Some(x) = w[2].get(i) else { return false };
				self.m.bits(r, x[0].as_str().unwrap_or(""), x[1].as_i64().unwrap_or(0), (v != 0.0) != (x[2] == 1));
			} else {
				self.m.num_at(r, w[0].as_str().unwrap_or(""), i, v);
			}
			return true;
		}
		let g = match v {
			Value::Str(s) if w[1] == "e" => {
				let Some(o) = w[2].as_object() else { return false };
				match o.keys().find(|k| *k == s).or_else(|| o.keys().find(|k| choice(k, p) == Some(s))) {
					Some(k) => Got::Word(k.clone()),
					None => return false,
				}
			}
			Value::List(l) if w[1] == "s" => Got::Words(l.iter().filter_map(|v| v.as_str().map(String::from)).collect()),
			Value::List(l) if w[1] == "B" => Got::Bools(l.iter().map(|v| v.as_bool().unwrap_or(false)).collect()),
			Value::Ref(k) if w[1] == "p" => {
				let x = self.give(*k);
				self.m.point(r, w[0].as_str().unwrap_or(""), x);
				return x.is_some();
			}
			Value::None if w[1] == "p" => Got::Ref(0),
			v => match self.got(v) {
				Some(g) => g,
				None => return false,
			},
		};
		self.m.put(r, w, &g)
	}
	fn got(&self, v: &Value) -> Option<Got> {
		let l = |l: &[f32]| Got::Nums(l.iter().map(|v| *v as f64).collect());
		Some(match v {
			Value::Bool(b) => Got::Bool(*b),
			Value::Int(i) => Got::Int(*i),
			Value::Float(f) => Got::Num(*f),
			Value::Vec2(v) => l(&v.to_array()),
			Value::Vec3(v) => l(&v.to_array()),
			Value::Vec4(v) => l(&v.to_array()),
			Value::Str(s) => Got::Text(s.clone()),
			Value::List(l) => Got::Nums(l.iter().map(Value::as_f64).collect::<Option<_>>()?),
			_ => return None,
		})
	}
	fn modifier(&mut self, r: Ref, m: &Modifier, who: &str) {
		let (Some(like), Some(def)) = (self.like(m), defs::def(DefKind::Modifier, &m.kind)) else {
			self.note(format!("{who}: the modifier {} ({}) has no counterpart in the file", m.name, m.kind));
			return;
		};
		let ty = like.str("modifier.name");
		let x = self.m.copy(&like, Some(r), &[]);
		self.m.text(x, "modifier.name", &m.name);
		self.numbers += 1;
		self.m.num(x, "modifier.persistent_uid", self.numbers as f64);
		self.switch(x, &ty, &[("show_viewport", m.show_viewport), ("show_render", m.show_render), ("show_in_editmode", m.show_edit)]);
		self.m.push(r, "modifiers", x);
		if m.kind == "nodes" {
			self.arguments(x, m, who);
		} else {
			self.params(x, &ty, &def, &m.params, &[], who);
		}
	}
	fn constraint(&mut self, r: Ref, list: &str, c: &r3d_core::Constraint, who: &str) {
		let bare = self.m.base.ids("OB").find(|a| a.id() == "Bare").unwrap();
		let like = bare.list("constraints").into_iter().find(|x| kind_here(&x.str("name")) == c.kind);
		let (Some(like), Some(def)) = (like, defs::def(DefKind::Constraint, &c.kind)) else {
			self.note(format!("{who}: the constraint {} ({}) has no counterpart in the file", c.name, c.kind));
			return;
		};
		let ty = format!("{}_CON", like.str("name"));
		let x = self.m.copy(&like, Some(r), &[]);
		self.m.text(x, "name", &c.name);
		self.m.push(r, list, x);
		self.switch(x, &ty, &[("mute", c.mute)]);
		self.m.num(x, "enforce", c.influence);
		// the one it is made from had nothing to look at, and is marked as useless
		self.m.bits(x, "flag", 4, false);
		let mut params = c.params.clone();
		// the axes of an object without a parent are its local space there
		for s in ["owner_space", "target_space"] {
			if let Some(v) = params.get_mut(s).filter(|v| v.as_str() == Some("own_axes")) {
				*v = "local".into();
			}
		}
		let mut done = vec!["target", "subtarget"];
		let get = |k: &str| def.get(&c.params, k);
		let to = self.give_id(c.target);
		match c.kind.as_str() {
			"armature" => {
				done.extend(["weight", "target_2", "target_3", "target_4", "subtarget_2", "subtarget_3", "subtarget_4", "weight_2", "weight_3", "weight_4"]);
				let like = like.list("data>targets").first().copied();
				self.m.clear(x, "data>targets");
				for i in 1..=4 {
					let of = |k: &str| get(&if i == 1 { k.to_string() } else { format!("{k}_{i}") });
					let t = if i == 1 { to } else { of("target").as_ref().and_then(|r| self.give(r)) };
					if let (Some(t), Some(like)) = (t, &like) {
						let y = self.m.copy(like, Some(r), &[]);
						let sub = of("subtarget");
						self.m.point(y, "tar", Some(t));
						self.m.text(y, "subtarget", if i == 1 { &c.subtarget } else { sub.as_str().unwrap_or("") });
						self.m.num(y, "weight", of("weight").as_f64().unwrap_or(1.0));
						self.m.push(x, "data>targets", y);
					}
				}
			}
			"child_of" => {
				done.push("inverse");
				let m: Vec<f64> = match get("inverse") { Value::List(l) if l.len() == 16 => l.iter().filter_map(Value::as_f64).collect(), _ => vec![] };
				// rows here, columns there
				let m = if m.len() == 16 { Mat4::from_cols_array(&std::array::from_fn(|i| m[i] as f32)).transpose() } else { Mat4::IDENTITY };
				self.m.nums(x, "data>invmat", m.to_cols_array());
				// (or the reference works it out anew when it opens the file)
				self.m.bits(x, "data>flag", 512, false);
			}
			// ours goes by the share of the way, not by the time of the curve
			"follow_path" => self.switch(x, &ty, &[("use_fixed_location", true)]),
			"transformation" => {
				for (side, map) in [("from", "map_from"), ("to", "map_to")] {
					let end = match get(map).as_str() { Some("rotation") => "_rot", Some("scale") => "_scale", _ => "" };
					for m in ["min", "max"] {
						let name = if side == "from" { if m == "min" { "from_min" } else { "from_max" } } else if m == "min" { "to_min" } else { "to_max" };
						done.push(name);
						let v = get(name).vec3().to_array();
						for (a, v) in ["x", "y", "z"].iter().zip(v) {
							self.set(x, &ty, &format!("{side}_{m}_{a}{end}"), Got::Num(v as f64));
						}
					}
				}
			}
			_ => {}
		}
		if c.kind != "armature" && self.m.has(x, "data>tar") {
			self.m.point(x, "data>tar", to);
			if self.m.has(x, "data>subtarget") {
				self.m.text(x, "data>subtarget", &c.subtarget);
			}
		}
		self.params(x, &ty, &def, &params, &done, who);
	}

	// ---- custom properties
	fn props(&mut self, r: Ref, field: &str, l: &PropMap) {
		if l.is_empty() {
			return;
		}
		let g = self.m.fresh(r, "IDProperty", 1);
		self.m.num(g, "type", 6);
		self.m.text(g, "name", "user_properties");
		for (k, v) in l {
			match self.prop(r, k, v) {
				Some(x) => self.join(g, x),
				None => self.note(format!("the property {k} has no place in the file")),
			}
		}
		self.m.point(r, field, Some(g));
	}
	/// Another member of a group.
	fn join(&mut self, g: Ref, x: Ref) {
		self.m.push(g, "data.group", x);
		let n = self.m.num_of(g, "len");
		self.m.num(g, "len", n + 1.0);
	}
	fn prop(&mut self, r: Ref, name: &str, v: &Value) -> Option<Ref> {
		let p = self.m.fresh(r, "IDProperty", 1);
		self.m.text(p, "name", name);
		let array = |me: &mut Self, sub: i64, n: usize, b: Vec<u8>| {
			me.m.num(p, "subtype", sub as f64);
			me.m.raw(p, "data.pointer", b);
			me.m.num(p, "len", n as f64);
			me.m.num(p, "totallen", n as f64);
			5
		};
		let floats = |l: &[f32]| l.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
		let kind = match v {
			Value::Str(s) => {
				self.m.text(p, "data.pointer", s);
				self.m.num(p, "len", s.len() as f64 + 1.0);
				self.m.num(p, "totallen", s.len() as f64 + 1.0);
				0
			}
			Value::Int(i) => {
				self.m.num(p, "data.val", (*i).clamp(i32::MIN as i64, i32::MAX as i64) as f64);
				1
			}
			Value::Float(f) => {
				let b = f.to_bits();
				self.m.nums(p, "data.val", [b as u32 as i32, (b >> 32) as u32 as i32]);
				8
			}
			Value::Bool(b) => {
				self.m.num(p, "data.val", *b as u8);
				10
			}
			Value::Vec2(v) => array(self, 2, 2, floats(&v.to_array())),
			Value::Vec3(v) => array(self, 2, 3, floats(&v.to_array())),
			Value::Vec4(v) => array(self, 2, 4, floats(&v.to_array())),
			Value::List(l) if !l.is_empty() && l.iter().all(|v| matches!(v, Value::Bool(_))) => array(self, 10, l.len(), l.iter().map(|v| (*v == Value::Bool(true)) as u8).collect()),
			Value::List(l) if !l.is_empty() && l.iter().all(|v| matches!(v, Value::Int(_))) => array(self, 1, l.len(), l.iter().flat_map(|v| (v.as_i64().unwrap() as i32).to_le_bytes()).collect()),
			Value::List(l) if !l.is_empty() && l.iter().all(|v| v.as_f64().is_some() && v.numeric()) => array(self, 8, l.len(), l.iter().flat_map(|v| v.as_f64().unwrap().to_le_bytes()).collect()),
			Value::Map(m) => {
				for (k, v) in m {
					if let Some(x) = self.prop(r, k, v) {
						self.join(p, x);
					}
				}
				6
			}
			Value::Ref(k) => {
				let x = self.give(*k)?;
				self.m.point(p, "data.pointer", Some(x));
				7
			}
			_ => return None,
		};
		self.m.num(p, "type", kind);
		Some(p)
	}
	/// A number the way sockets keep it.
	fn prop_float(&mut self, r: Ref, name: &str, v: f64) -> Ref {
		let p = self.m.fresh(r, "IDProperty", 1);
		self.m.text(p, "name", name);
		self.m.num(p, "type", 2);
		self.m.num(p, "data.val", (v as f32).to_bits() as i32);
		p
	}
	fn selecting(&self) -> bool {
		self.only
	}
	fn light_like(l: &Light) -> &'static str {
		match l.kind { LightKind::Point => "POINT", LightKind::Sun => "SUN", LightKind::Spot => "SPOT", LightKind::Area | LightKind::Card => "AREA" }
	}
}
/// Flags of an object in a view layer: it can be seen and selected.
const BASE: i64 = 214;
