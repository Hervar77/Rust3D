//! 3MF, the format of 3D printing: closed bodies in real units, with colours, materials and pictures.
//! Written from the specifications of the 3MF Consortium (core, materials and properties, production).
use crate::common::{Body, Look, Map, Space, flipped, lines, look_of, material};
use crate::gltf_in::set_matrix;
use anyhow::{Context, Result, bail, ensure};
use glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::{AttrData, Attribute, ColorSpace, Document, Domain, Id, Image, Material, Mesh, Object, attr, decompose};
use roxmltree::Node;
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write;
use std::path::Path;

const CORE: &str = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
const LOOKS: &str = "http://schemas.microsoft.com/3dmanufacturing/material/2015/02";
const MODEL: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";
const PICTURE: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dtexture";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
/// Corners of a model that go into the file without a triangle that has two of them in one place.
type Tri = ([u32; 3], usize);

pub struct Report {
	pub objects: usize,
	pub triangles: usize,
	/// width, depth and height in millimetres
	pub size: Vec3,
	pub notes: Vec<String>,
}

fn screen(v: f32) -> u8 {
	let v = v.clamp(0.0, 1.0);
	((if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0 + 0.5) as u8
}
fn light(c: u8) -> f32 {
	let v = c as f32 / 255.0;
	if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
fn hex(c: Vec4) -> String {
	format!("#{:02X}{:02X}{:02X}{:02X}", screen(c.x), screen(c.y), screen(c.z), (c.w.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}
fn unhex(s: &str) -> Option<Vec4> {
	let s = s.trim().strip_prefix('#')?;
	let b = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
	Some(Vec4::new(light(b(0)?), light(b(2)?), light(b(4)?), b(6).unwrap_or(255) as f32 / 255.0))
}
/// A name as that of a file in the package.
fn word(s: &str) -> String {
	s.chars().map(|c| if c.is_ascii_alphanumeric() || "-_".contains(c) { c } else { '_' }).collect()
}
fn clean(s: &str) -> String {
	let mut o = String::with_capacity(s.len());
	for c in s.chars() {
		match c {
			'&' => o.push_str("&amp;"),
			'<' => o.push_str("&lt;"),
			'>' => o.push_str("&gt;"),
			'"' => o.push_str("&quot;"),
			c if c.is_control() => {}
			c => o.push(c),
		}
	}
	o
}

/// Where the colour of a face comes from in the file.
#[derive(Clone, Copy, PartialEq)]
enum Paint {
	None,
	Base(usize),
	Picture(usize),
	/// first number of a colour in the group of all corner colours
	Colors(u32),
}
#[derive(Default)]
struct Out<'a> {
	/// materials in the order of the file
	looks: Vec<(Id<Material>, Look)>,
	/// material -> picture on it: number of the resource, its place
	pictures: FxHashMap<Id<Material>, Option<(u32, Map)>>,
	files: Vec<(String, Vec<u8>)>,
	/// resources that have to stand before the objects
	before: Vec<String>,
	/// objects with the same contents
	same: FxHashMap<Vec<usize>, u32>,
	next: u32,
	base: u32,
	doc: Option<&'a Document>,
}
impl Out<'_> {
	fn id(&mut self) -> u32 {
		self.next += 1;
		self.next
	}
	fn look(&mut self, id: Id<Material>) -> Result<usize> {
		if let Some(i) = self.looks.iter().position(|l| l.0 == id) {
			return Ok(i);
		}
		let doc = self.doc.unwrap();
		let l = look_of(doc, id);
		let map = l.maps.iter().find(|m| m.input == "Base Color" && m.channel.is_empty()).cloned();
		let pic = match map.and_then(|m| Some((doc.images.get(m.image)?, m))) {
			Some((i, m)) => {
				let (w, h, mut b) = crate::common::pixels(i)?;
				if m.factor != Vec4::ONE {
					b.as_chunks_mut::<4>().0.iter_mut().for_each(|p| (0..3).for_each(|c| p[c] = screen(light(p[c]) * m.factor[c])));
				}
				// the name of the material is only kept in that of its picture
				let word = word(&l.name);
				let name = (0..).map(|k| if k == 0 { format!("3D/Textures/{word}.png") } else { format!("3D/Textures/{word}.{k:03}.png") }).find(|n| self.files.iter().all(|f| !f.0.eq_ignore_ascii_case(n))).unwrap();
				let id = self.id();
				let tile = match m.extension { "extend" => "clamp", "mirror" => "mirror", _ => "wrap" };
				self.before.push(format!("<m:texture2d id=\"{id}\" path=\"/{name}\" contenttype=\"image/png\" tilestyleu=\"{tile}\" tilestylev=\"{tile}\" filter=\"{}\"/>\n", if m.closest { "nearest" } else { "auto" }));
				self.files.push((name, crate::common::png(w, h, &b)?));
				Some((id, m))
			}
			None => None,
		};
		self.pictures.insert(id, pic);
		self.looks.push((id, l));
		Ok(self.looks.len() - 1)
	}
}

/// Does a face with this material show the colours of the corners?
fn shows_colors(doc: &Document, id: Option<Id<Material>>, name: &str) -> bool {
	let Some(m) = id.and_then(|i| doc.materials.get(i)) else { return true };
	m.nodes.nodes.iter().any(|n| (n.kind == "attribute" && n.params.get("name").and_then(|v| v.as_str()) == Some(name) || n.kind == "vertex_color") && m.nodes.links.iter().any(|l| l.from == n.id))
}

/// `scale`: units of the scene to millimetres.
pub fn write(doc: &Document, l: &[Body], path: &Path, scale: f32) -> Result<Report> {
	let mut o = Out { doc: Some(doc), ..Default::default() };
	let (display, base) = (o.id(), o.id());
	o.base = base;
	let mut objects: Vec<String> = Vec::new();
	let mut items = String::new();
	let mut r = Report { objects: 0, triangles: 0, size: Vec3::ZERO, notes: vec![] };
	let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
	for b in l.iter().filter(|b| b.mesh.faces() > 0) {
		let m = &b.mesh;
		// a mirrored body cannot be placed by its matrix, it is written the way it stands
		let turn = flipped(&b.matrix);
		let key: Vec<usize> = [m.positions.key(), m.corner_verts.key(), m.face_offsets.key(), if turn { items.len() + 1 } else { 0 }].into_iter().chain(b.materials.iter().map(|m| m.map_or(0, |m| m.idx as usize + 1))).chain(m.attrs.values().map(|a| a.data.key())).collect();
		let at = if turn { Mat4::IDENTITY } else { b.matrix };
		let place = |p: Vec3| (if turn { b.matrix.transform_point3(p) } else { p }) * scale;
		for p in m.positions.iter() {
			let p = b.matrix.transform_point3(*p) * scale;
			(lo, hi) = (lo.min(p), hi.max(p));
		}
		let id = match o.same.get(&key) {
			Some(id) => *id,
			None => {
				let id = object(&mut o, &mut objects, b, turn, place, &mut r)?;
				let Some(id) = id else { continue };
				o.same.insert(key, id);
				id
			}
		};
		let (x, y, z, w) = (at.x_axis, at.y_axis, at.z_axis, at.w_axis.truncate() * scale);
		let _ = writeln!(items, "<item objectid=\"{id}\" transform=\"{} {} {} {} {} {} {} {} {} {} {} {}\" partnumber=\"{}\"/>", x.x, x.y, x.z, y.x, y.y, y.z, z.x, z.y, z.z, w.x, w.y, w.z, clean(&b.name));
		r.objects += 1;
		r.triangles += m.triangles();
	}
	ensure!(r.objects > 0, "there is nothing with faces to print; curves need a thickness first");
	r.size = hi - lo;
	// ---- the model
	let mut parts = vec![format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"{CORE}\" xmlns:m=\"{LOOKS}\">\n<metadata name=\"Application\">Rust3D {}</metadata>\n<metadata name=\"Title\">{}</metadata>\n<resources>\n", env!("CARGO_PKG_VERSION"), clean(&crate::common::stem(path)))];
	if !o.looks.is_empty() {
		let mut s = format!("<m:pbmetallicdisplayproperties id=\"{display}\">\n");
		for (_, l) in &o.looks {
			let _ = writeln!(s, "<m:pbmetallic name=\"{}\" metallicness=\"{}\" roughness=\"{}\"/>", clean(&l.name), l.metallic.clamp(0.0, 1.0), l.roughness.clamp(0.0, 1.0));
		}
		let _ = write!(s, "</m:pbmetallicdisplayproperties>\n<basematerials id=\"{base}\" displaypropertiesid=\"{display}\">\n");
		for (_, l) in &o.looks {
			let _ = writeln!(s, "<base name=\"{}\" displaycolor=\"{}\"/>", clean(&l.name), hex(l.base));
		}
		s.push_str("</basematerials>\n");
		parts.push(s);
	}
	parts.append(&mut o.before);
	parts.append(&mut objects);
	parts.push(format!("</resources>\n<build>\n{items}</build>\n</model>\n"));
	// ---- the package round it
	let rels = |l: &[(String, &str)]| {
		let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"{RELS}\">\n");
		for (i, (to, ty)) in l.iter().enumerate() {
			let _ = writeln!(s, "<Relationship Target=\"/{to}\" Id=\"rel{i}\" Type=\"{ty}\"/>");
		}
		(s + "</Relationships>\n").into_bytes()
	};
	let types = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n<Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\n<Default Extension=\"png\" ContentType=\"image/png\"/>\n</Types>\n";
	let mut all = vec![("[Content_Types].xml".to_string(), types.as_bytes().to_vec()), ("_rels/.rels".to_string(), rels(&[("3D/3dmodel.model".into(), MODEL)])), ("3D/3dmodel.model".to_string(), parts.concat().into_bytes())];
	if !o.files.is_empty() {
		all.push(("3D/_rels/3dmodel.model.rels".into(), rels(&o.files.iter().map(|f| (f.0.clone(), PICTURE)).collect::<Vec<_>>())));
		all.append(&mut o.files);
	}
	crate::common::write(path, &crate::zip::print(&all, true)?)?;
	Ok(r)
}
/// One body as an object of the file, with what its triangles are painted with.
fn object(o: &mut Out, objects: &mut Vec<String>, b: &Body, turn: bool, place: impl Fn(Vec3) -> Vec3 + Sync, r: &mut Report) -> Result<Option<u32>> {
	let (m, doc) = (&b.mesh, o.doc.unwrap());
	let (tris, faces) = m.tris();
	let list: Vec<Tri> = tris.iter().zip(&faces).filter(|(t, _)| { let [x, y, z] = t.map(|c| m.corner_verts[c as usize]); x != y && y != z && z != x }).map(|(t, f)| (if turn { [t[0], t[2], t[1]] } else { *t }, *f as usize)).collect();
	if list.is_empty() {
		return Ok(None);
	}
	let (open, inside) = r3d_geom::wall::faults(m);
	if open > 0 {
		r.notes.push(format!("{}: {open} edges do not have exactly two faces; a slicer has to repair it, or close it here (mesh.fill_holes, object.remesh)", b.name));
	} else if inside {
		r.notes.push(format!("{}: its faces look inwards; turn them round (mesh.recalc_normals)", b.name));
	}
	// ---- what each material slot is painted with
	let color = m.attrs.get(&m.active_color).or_else(|| m.attrs.get(attr::COLOR)).filter(|a| matches!(a.domain, Domain::Vertex | Domain::Corner) && matches!(a.data, AttrData::Vec4(_) | AttrData::Vec3(_)));
	let named = if m.attrs.contains_key(&m.active_color) { m.active_color.as_str() } else { attr::COLOR };
	let mut slots: Vec<Paint> = Vec::new();
	for k in 0..b.materials.len().max(1) {
		let id = b.materials.get(k).copied().flatten().filter(|i| doc.materials.get(*i).is_some());
		slots.push(match id {
			_ if color.is_some() && shows_colors(doc, id, named) => Paint::Colors(0),
			Some(i) => {
				let n = o.look(i)?;
				if o.pictures[&i].is_some() && m.uvs().is_some_and(|u| u.len() == m.corners()) { Paint::Picture(n) } else { Paint::Base(n) }
			}
			None => Paint::None,
		});
	}
	let paint = |f: usize| slots.get(m.material_of(f)).copied().unwrap_or(Paint::None);
	let used: FxHashSet<usize> = list.iter().map(|t| m.material_of(t.1)).collect();
	// ---- colours of corners, each once
	let mut group = (0, vec![]);
	if let Some(a) = color.filter(|_| used.iter().any(|k| matches!(slots.get(*k), Some(Paint::Colors(_))))) {
		let mut seen: FxHashMap<String, u32> = FxHashMap::default();
		let id = o.id();
		let mut s = format!("<m:colorgroup id=\"{id}\">\n");
		let of: Vec<u32> = (0..a.data.len()).map(|i| {
			let h = hex(a.data.get4(i));
			let n = seen.len() as u32;
			*seen.entry(h).or_insert_with_key(|h| {
				let _ = writeln!(s, "<m:color color=\"{h}\"/>");
				n
			})
		}).collect();
		s.push_str("</m:colorgroup>\n");
		objects.push(s);
		group = (id, if a.domain == Domain::Vertex { m.corner_verts.iter().map(|v| of[*v as usize]).collect() } else { of });
	}
	// ---- places on pictures, each once
	let mut places: FxHashMap<usize, (u32, Vec<u32>)> = FxHashMap::default();
	for (k, p) in slots.iter().enumerate().filter(|(k, _)| used.contains(k)) {
		let Paint::Picture(n) = p else { continue };
		let (tex, map) = o.pictures[&o.looks[*n].0].clone().unwrap();
		let uv = m.vec2s(&map.uv).filter(|u| u.len() == m.corners()).or_else(|| m.uvs()).unwrap();
		let (sin, cos) = map.rotation.sin_cos();
		let at = |c: usize| {
			let u = uv[c] * map.scale;
			Vec2::new(cos * u.x - sin * u.y, sin * u.x + cos * u.y) + map.offset + 0.0
		};
		let id = o.id();
		let mut s = format!("<m:texture2dgroup id=\"{id}\" texid=\"{tex}\">\n");
		let mut seen: FxHashMap<[u32; 2], u32> = FxHashMap::default();
		let mut of = vec![0u32; m.corners()];
		for c in (0..m.faces()).filter(|f| m.material_of(*f) == k).flat_map(|f| m.face_range(f)) {
			let u = at(c);
			let n = seen.len() as u32;
			of[c] = *seen.entry(u.to_array().map(f32::to_bits)).or_insert_with(|| {
				let _ = writeln!(s, "<m:tex2coord u=\"{}\" v=\"{}\"/>", u.x, u.y);
				n
			});
		}
		s.push_str("</m:texture2dgroup>\n");
		objects.push(s);
		places.insert(k, (id, of));
	}
	// ---- the body; what most formats call the first material is that of the whole
	let id = o.id();
	let base = o.base;
	let whole = match paint(list[0].1) {
		Paint::Base(n) => Some(n),
		_ => slots.iter().find_map(|p| if let Paint::Base(n) = p { Some(*n) } else { None }),
	};
	let mut s = format!("<object id=\"{id}\" type=\"model\" name=\"{}\"", clean(&b.name));
	if let Some(n) = whole {
		let _ = write!(s, " pid=\"{base}\" pindex=\"{n}\"");
	}
	objects.push(s + ">\n<mesh>\n<vertices>\n");
	objects.extend(lines(m.verts(), |s, i| {
		let p = place(m.positions[i]);
		let _ = writeln!(s, "<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", p.x, p.y, p.z);
	}));
	objects.push("</vertices>\n<triangles>\n".into());
	objects.extend(lines(list.len(), |s, i| {
		let (t, f) = list[i];
		let [x, y, z] = t.map(|c| m.corner_verts[c as usize]);
		let _ = write!(s, "<triangle v1=\"{x}\" v2=\"{y}\" v3=\"{z}\"");
		let of = match paint(f) {
			Paint::Base(n) if Some(n) != whole => {
				let _ = write!(s, " pid=\"{base}\" p1=\"{n}\"");
				None
			}
			Paint::Colors(_) => Some((group.0, &group.1)),
			Paint::Picture(_) => places.get(&m.material_of(f)).map(|p| (p.0, &p.1)),
			_ => None,
		};
		if let Some((id, of)) = of {
			let [p, q, r] = t.map(|c| of[c as usize]);
			let _ = write!(s, " pid=\"{id}\" p1=\"{p}\" p2=\"{q}\" p3=\"{r}\"");
		}
		s.push_str("/>\n");
	}));
	objects.push("</triangles>\n</mesh>\n</object>\n".into());
	Ok(Some(id))
}

// ---- reading
/// Things triangles can be painted with.
enum Res {
	Bases(Vec<Id<Material>>),
	Colors(Vec<Vec4>),
	Places(u32, Vec<Vec2>),
	/// several of the others at once: which, then for every entry its number in each
	Many(Vec<u32>, Vec<Vec<u32>>),
}
#[derive(Clone)]
enum Shape {
	Mesh(Id<Mesh>, String),
	Parts(Vec<((usize, u32), Mat4)>, String),
}
/// Something laid out for printing.
struct Item {
	of: (usize, u32),
	at: Mat4,
	shown: bool,
	name: String,
}
struct In<'a> {
	doc: &'a mut Document,
	/// files of the package by their lower case names
	files: FxHashMap<String, Vec<u8>>,
	/// from the file to the scene
	basis: Mat4,
	/// model parts by name
	parts: Vec<String>,
	shapes: FxHashMap<(usize, u32), Shape>,
	res: FxHashMap<(usize, u32), Res>,
	pictures: FxHashMap<(usize, u32), (String, &'static str, bool)>,
	made: FxHashMap<(usize, u32), Id<Material>>,
	plain: FxHashMap<[u32; 4], Id<Material>>,
	names: FxHashMap<(u32, u32), (String, bool)>,
	notes: Vec<String>,
}
fn tag<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
	n.children().filter(move |c| c.tag_name().name() == name)
}
fn number<T: std::str::FromStr>(n: Node, name: &str) -> Option<T> {
	n.attribute(name)?.trim().parse().ok()
}
fn must<T: std::str::FromStr>(n: Node, name: &str) -> Result<T> {
	number(n, name).with_context(|| format!("line {}: <{}> without a proper {name}", n.document().text_pos_at(n.range().start).row, n.tag_name().name()))
}
fn matrix(n: Node) -> Result<Mat4> {
	let Some(t) = n.attribute("transform") else { return Ok(Mat4::IDENTITY) };
	let v: Vec<f32> = t.split_ascii_whitespace().filter_map(|v| v.parse().ok()).collect();
	ensure!(v.len() == 12 && v.iter().all(|v| v.is_finite()), "a transform needs 12 numbers, not \"{t}\"");
	Ok(Mat4::from_cols(Vec4::new(v[0], v[1], v[2], 0.0), Vec4::new(v[3], v[4], v[5], 0.0), Vec4::new(v[6], v[7], v[8], 0.0), Vec4::new(v[9], v[10], v[11], 1.0)))
}
/// The path of a part of the package, however it is written.
fn inside(p: &str) -> String {
	p.trim_start_matches('/').replace('\\', "/").to_lowercase()
}
fn parse(b: &[u8]) -> Result<String> {
	Ok(match b {
		[0xFF, 0xFE, r @ ..] => String::from_utf16_lossy(&r.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()),
		[0xFE, 0xFF, r @ ..] => String::from_utf16_lossy(&r.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect::<Vec<_>>()),
		b => std::str::from_utf8(b).context("the model is not text")?.trim_start_matches('\u{feff}').to_string(),
	})
}
fn xml(t: &str) -> Result<roxmltree::Document<'_>> {
	roxmltree::Document::parse(t).context("the model cannot be read")
}

/// `basis`: axes and size of the file in millimetres, seen from the scene.
pub fn read(doc: &mut Document, path: &Path, sp: &Space) -> Result<(Vec<Id<Object>>, Vec<String>)> {
	let files: FxHashMap<String, Vec<u8>> = crate::zip::parse(&std::fs::read(path).with_context(|| path.display().to_string())?)?.into_iter().map(|(n, b)| (inside(&n), b)).collect();
	// the package says which of its files is the model
	let root = files.get("_rels/.rels").and_then(|b| {
		let t = parse(b).ok()?;
		let d = xml(&t).ok()?;
		d.descendants().find(|n| n.attribute("Type") == Some(MODEL)).and_then(|n| n.attribute("Target")).map(inside)
	});
	let root = root.filter(|r| files.contains_key(r)).or_else(|| files.keys().filter(|k| k.ends_with(".model")).min_by_key(|k| (k.len(), (*k).clone())).cloned()).context("there is no model in this package")?;
	let mut i = In { doc, files, basis: sp.basis(), parts: vec![], shapes: Default::default(), res: Default::default(), pictures: Default::default(), made: Default::default(), plain: Default::default(), names: Default::default(), notes: vec![] };
	i.slicer();
	let mut items: Vec<Item> = Vec::new();
	i.part(&root, &mut items)?;
	if items.is_empty() {
		// nothing is laid out for printing: all that is no part of something else
		let inner: FxHashSet<(usize, u32)> = i.shapes.values().filter_map(|s| if let Shape::Parts(l, _) = s { Some(l) } else { None }).flatten().map(|p| p.0).collect();
		let mut l: Vec<_> = i.shapes.keys().filter(|k| !inner.contains(k)).copied().collect();
		l.sort_unstable();
		items = l.into_iter().map(|k| Item { of: k, at: Mat4::IDENTITY, shown: true, name: String::new() }).collect();
	}
	let mut out = Vec::new();
	let stem = crate::common::stem(path);
	let mut copies: FxHashMap<(usize, u32), usize> = FxHashMap::default();
	items.iter().for_each(|x| *copies.entry(x.of).or_default() += 1);
	for x in items {
		let first = out.len();
		i.place(x.of, x.at, x.shown, None, &stem, &mut out, 0)?;
		// copies of one shape may be told apart by the names of the items
		if let (true, Some(o)) = (copies[&x.of] > 1 && !x.name.is_empty(), out.get(first)) {
			i.doc.rename((*o).into(), &x.name);
		}
	}
	ensure!(!out.is_empty(), "there is nothing in this package");
	Ok((out, i.notes))
}
impl In<'_> {
	fn note(&mut self, s: String) {
		if !self.notes.contains(&s) {
			self.notes.push(s);
		}
	}
	/// Slicers keep the names of objects and parts beside the model.
	fn slicer(&mut self) {
		for f in ["metadata/model_settings.config", "metadata/slic3r_pe_model.config"] {
			let Some(t) = self.files.get(f).and_then(|b| parse(b).ok()) else { continue };
			let Ok(d) = xml(&t) else { continue };
			for o in d.descendants().filter(|n| n.tag_name().name() == "object") {
				let Some(id) = number::<u32>(o, "id") else { continue };
				for (n, part) in std::iter::once((o, 0)).chain(tag(o, "part").filter_map(|p| Some((p, number::<u32>(p, "id")?)))) {
					let name = tag(n, "metadata").find(|m| m.attribute("key") == Some("name")).and_then(|m| m.attribute("value")).unwrap_or("");
					let tool = n.attribute("subtype").is_some_and(|s| s != "normal_part");
					self.names.insert((id, part), (name.into(), tool));
				}
			}
		}
	}
	/// Everything one model part holds. Parts it takes things from are read on the way.
	fn part(&mut self, name: &str, items: &mut Vec<Item>) -> Result<usize> {
		if let Some(i) = self.parts.iter().position(|p| p == name) {
			return Ok(i);
		}
		ensure!(self.parts.len() < 100_000, "the package names too many parts");
		let me = self.parts.len();
		self.parts.push(name.into());
		let t = parse(self.files.get(name).with_context(|| format!("the package names {name}, which is not in it"))?)?;
		let d = xml(&t)?;
		let model = d.root_element();
		ensure!(model.tag_name().name() == "model", "{name} is not a 3MF model");
		let unit = match model.attribute("unit").unwrap_or("millimeter") {
			"micron" => 0.001,
			"millimeter" => 1.0,
			"centimeter" => 10.0,
			"inch" => 25.4,
			"foot" => 304.8,
			"meter" => 1000.0,
			u => bail!("{u} is not a unit of 3MF"),
		};
		let basis = self.basis * Mat4::from_scale(Vec3::splat(unit));
		let back = basis.inverse();
		for r in tag(model, "resources").flat_map(|r| r.children()).filter(|n| n.is_element()) {
			let id: u32 = must(r, "id")?;
			let key = (me, id);
			match r.tag_name().name() {
				"basematerials" => {
					let look = number::<u32>(r, "displaypropertiesid").and_then(|p| tag(model, "resources").flat_map(|r| r.children()).find(|n| number(*n, "id") == Some(p)));
					let look: Vec<Node> = look.map(|l| tag(l, "pbmetallic").collect()).unwrap_or_default();
					let mut l = Vec::new();
					for (k, b) in tag(r, "base").enumerate() {
						let base = b.attribute("displaycolor").and_then(unhex).unwrap_or(Vec4::new(0.8, 0.8, 0.8, 1.0));
						let or = Look::default();
						let of = |n: &str, or: f32| look.get(k).and_then(|p| number(*p, n)).unwrap_or(or);
						l.push(self.doc.add(material(&Look { name: b.attribute("name").filter(|n| !n.is_empty()).unwrap_or("Material").into(), base, metallic: of("metallicness", or.metallic), roughness: of("roughness", or.roughness), blend: base.w < 1.0, ..or })));
					}
					self.res.insert(key, Res::Bases(l));
				}
				"colorgroup" => drop(self.res.insert(key, Res::Colors(tag(r, "color").map(|c| c.attribute("color").and_then(unhex).unwrap_or(Vec4::ONE)).collect()))),
				"texture2d" => {
					let tile = match r.attribute("tilestyleu").unwrap_or("wrap") { "clamp" | "none" => "extend", "mirror" => "mirror", _ => "repeat" };
					self.pictures.insert(key, (r.attribute("path").unwrap_or("").into(), tile, r.attribute("filter") == Some("nearest")));
				}
				"texture2dgroup" => {
					let l = tag(r, "tex2coord").map(|c| Ok(Vec2::new(must(c, "u")?, must(c, "v")?))).collect::<Result<_>>()?;
					self.res.insert(key, Res::Places(must(r, "texid")?, l));
				}
				"compositematerials" => {
					// a mixture shows what it has most of
					let of: Vec<u32> = r.attribute("matindices").unwrap_or("").split_ascii_whitespace().filter_map(|v| v.parse().ok()).collect();
					let l = tag(r, "composite").map(|c| {
						let v: Vec<f32> = c.attribute("values").unwrap_or("").split_ascii_whitespace().filter_map(|v| v.parse().ok()).collect();
						vec![v.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).and_then(|m| of.get(m.0)).copied().unwrap_or(0)]
					}).collect();
					self.res.insert(key, Res::Many(vec![must(r, "matid")?], l));
					self.note("mixtures of materials show the one they have most of".into());
				}
				"multiproperties" => {
					let words = |s: Option<&str>| s.unwrap_or("").split_ascii_whitespace().filter_map(|v| v.parse().ok()).collect::<Vec<u32>>();
					let l = tag(r, "multi").map(|m| words(m.attribute("pindices"))).collect();
					self.res.insert(key, Res::Many(words(r.attribute("pids")), l));
				}
				"object" => self.object(me, r, basis, back, items)?,
				_ => {}
			}
		}
		for b in tag(model, "build").flat_map(|b| tag(b, "item")) {
			// only what the first part lays out is printed
			if me == 0 {
				let at = match b.attributes().find(|a| a.name() == "path") {
					Some(p) => self.part(&inside(p.value()), items)?,
					None => me,
				};
				items.push(Item { of: (at, must(b, "objectid")?), at: basis * matrix(b)? * back, shown: b.attribute("printable") != Some("0"), name: b.attribute("partnumber").unwrap_or("").into() });
			}
		}
		Ok(me)
	}
	fn object(&mut self, me: usize, r: Node, basis: Mat4, back: Mat4, items: &mut Vec<Item>) -> Result<()> {
		let id: u32 = must(r, "id")?;
		let name = r.attribute("name").unwrap_or("").to_string();
		if let Some(l) = tag(r, "components").next() {
			let mut parts = Vec::new();
			for c in tag(l, "component") {
				let at = match c.attributes().find(|a| a.name() == "path") {
					Some(p) => self.part(&inside(p.value()), items)?,
					None => me,
				};
				parts.push(((at, must(c, "objectid")?), basis * matrix(c)? * back));
			}
			self.shapes.insert((me, id), Shape::Parts(parts, name));
			return Ok(());
		}
		let Some(m) = tag(r, "mesh").next() else {
			self.note(format!("{}: only meshes and their parts are read", if name.is_empty() { format!("object {id}") } else { name }));
			return Ok(());
		};
		if m.children().any(|c| c.tag_name().name() == "beamlattice") {
			self.note(format!("{}: the beams of its lattice are left out", if name.is_empty() { format!("object {id}") } else { name.clone() }));
		}
		let mut p: Vec<Vec3> = Vec::new();
		for v in tag(m, "vertices").flat_map(|v| tag(v, "vertex")) {
			p.push(basis.transform_point3(Vec3::new(must(v, "x")?, must(v, "y")?, must(v, "z")?)));
		}
		ensure!(p.iter().all(|p| p.is_finite()), "the file holds numbers that are not finite");
		// ---- triangles with what they are painted with
		let whole: Option<(u32, u32)> = number(r, "pid").map(|i| (i, number(r, "pindex").unwrap_or(0)));
		let mut faces: Vec<[u32; 3]> = Vec::new();
		let mut paint: Vec<Option<(u32, [u32; 3])>> = Vec::new();
		for t in tag(m, "triangles").flat_map(|v| tag(v, "triangle")) {
			let f: [u32; 3] = [must(t, "v1")?, must(t, "v2")?, must(t, "v3")?];
			ensure!(f.iter().all(|v| (*v as usize) < p.len()), "object {id}: a triangle names the point {}, there are {}", f.iter().max().unwrap(), p.len());
			if f[0] == f[1] || f[1] == f[2] || f[2] == f[0] {
				continue;
			}
			faces.push(f);
			paint.push(match number::<u32>(t, "p1") {
				Some(a) => number(t, "pid").or(whole.map(|w| w.0)).map(|i| (i, [a, number(t, "p2").unwrap_or(a), number(t, "p3").unwrap_or(a)])),
				None => whole.map(|w| (w.0, [w.1; 3])),
			});
		}
		let title = if name.is_empty() { "Mesh".to_string() } else { name.clone() };
		let mut mesh = Mesh::from_faces(&title, p, &faces);
		self.paint(me, &mut mesh, &paint);
		r3d_geom::normals::smooth_by_angle(&mut mesh, 40f32.to_radians(), false);
		let mesh = self.doc.add(mesh);
		self.shapes.insert((me, id), Shape::Mesh(mesh, name));
		Ok(())
	}
	fn paint(&mut self, me: usize, m: &mut Mesh, paint: &[Option<(u32, [u32; 3])>]) {
		if paint.iter().all(Option::is_none) {
			return;
		}
		// faces with a colour of their own get materials; colours that change within a face stay on the corners
		let mut kinds: FxHashSet<[u32; 4]> = FxHashSet::default();
		let mut even = true;
		for (id, at) in paint.iter().flatten() {
			if let Some((Res::Colors(l), at)) = self.find(me, *id, *at, |r| matches!(r, Res::Colors(_))) {
				let c = at.map(|i| l.get(i as usize).copied().unwrap_or(Vec4::ONE).to_array().map(f32::to_bits));
				even &= c[0] == c[1] && c[1] == c[2];
				if kinds.len() < 300 {
					kinds.insert(c[0]);
				}
			}
		}
		let even = even && kinds.len() <= 256;
		let mut slots: Vec<Id<Material>> = Vec::new();
		let mut index = vec![0i32; m.faces()];
		let (mut uv, mut color): (Vec<Vec2>, Vec<Vec4>) = Default::default();
		let mut many: Option<Id<Material>> = None;
		let mut last: Option<((u32, u32), i32)> = None;
		for (f, p) in paint.iter().enumerate() {
			let Some((id, at)) = *p else { continue };
			// a picture says most, then colours, then a material
			let slot = if let Some((Res::Places(tex, l), at)) = self.find(me, id, at, |r| matches!(r, Res::Places(..))) {
				uv.resize(m.corners(), Vec2::ZERO);
				(0..3).for_each(|k| uv[f * 3 + k] = l.get(at[k] as usize).copied().unwrap_or_default());
				let tex = *tex;
				self.picture(me, tex)
			} else if let Some((Res::Colors(l), at)) = self.find(me, id, at, |r| matches!(r, Res::Colors(_))) {
				let c = at.map(|i| l.get(i as usize).copied().unwrap_or(Vec4::ONE));
				if even {
					Some(self.colored(c[0]))
				} else {
					color.resize(m.corners(), Vec4::ONE);
					color[f * 3..f * 3 + 3].copy_from_slice(&c);
					Some(*many.get_or_insert_with(|| self.doc.add(material(&Look { name: "Colors".into(), vertex_color: true, ..Default::default() }))))
				}
			} else {
				if let Some((_, i)) = last.filter(|l| l.0 == (id, at[0])) {
					index[f] = i;
					continue;
				}
				match self.find(me, id, at, |r| matches!(r, Res::Bases(_))) {
					Some((Res::Bases(l), at)) => l.get(at[0] as usize).copied(),
					_ => None,
				}
			};
			let Some(slot) = slot else { continue };
			index[f] = slots.iter().position(|s| *s == slot).unwrap_or_else(|| {
				slots.push(slot);
				slots.len() - 1
			}) as i32;
			last = Some(((id, at[0]), index[f]));
		}
		m.materials = slots;
		if index.iter().any(|i| *i != 0) {
			m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(index.into()));
		}
		if !uv.is_empty() {
			m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
			m.active_uv = attr::UV.into();
		}
		if !color.is_empty() {
			m.active_color = attr::COLOR.into();
			m.attrs.insert(attr::COLOR.into(), on_points(m, color));
		}
	}
	/// The property `id` of a face, or the one among several at once that `want` asks for.
	fn find(&self, me: usize, id: u32, at: [u32; 3], want: fn(&Res) -> bool) -> Option<(&Res, [u32; 3])> {
		let r = self.res.get(&(me, id))?;
		if want(r) {
			return Some((r, at));
		}
		let Res::Many(ids, l) = r else { return None };
		ids.iter().enumerate().find_map(|(k, i)| {
			let r = self.res.get(&(me, *i))?;
			// a mixture has a material behind it
			let at = at.map(|a| l.get(a as usize).and_then(|m| m.get(k)).copied().unwrap_or(0));
			if want(r) { Some((r, at)) } else { None }
		})
	}
	fn colored(&mut self, c: Vec4) -> Id<Material> {
		let doc = &mut *self.doc;
		*self.plain.entry(c.to_array().map(f32::to_bits)).or_insert_with(|| doc.add(material(&Look { name: hex(c)[..if c.w < 1.0 { 9 } else { 7 }].into(), base: c, blend: c.w < 1.0, ..Default::default() })))
	}
	fn picture(&mut self, me: usize, tex: u32) -> Option<Id<Material>> {
		if let Some(m) = self.made.get(&(me, tex)) {
			return Some(*m);
		}
		let (path, extension, closest) = self.pictures.get(&(me, tex))?.clone();
		let name = crate::common::stem(Path::new(&path));
		let image: Option<Id<Image>> = match self.files.get(&inside(&path)).cloned() {
			Some(b) => match crate::common::image(self.doc, &name, &b, "", ColorSpace::Srgb) {
				Ok(i) => Some(i),
				Err(e) => {
					self.note(format!("the picture {path} cannot be read: {}", e.root_cause()));
					None
				}
			},
			None => {
				self.note(format!("the picture {path} is not in the package"));
				None
			}
		};
		let maps = image.map(|i| Map { extension, closest, ..Map::new("Base Color", i, "") }).into_iter().collect();
		// a material and its picture are two things there; ours are called the same
		let own = self.res.iter().filter(|r| r.0.0 == me).filter_map(|r| if let Res::Bases(l) = r.1 { Some(l) } else { None }).flatten().copied().find(|m| self.doc.materials.get(*m).is_some_and(|m| word(&m.name) == name));
		let m = match own {
			Some(m) => {
				let l = Look { maps, blend: false, ..look_of(self.doc, m) };
				*self.doc.materials.get_mut(m).unwrap() = material(&l);
				m
			}
			None => self.doc.add(material(&Look { name, maps, ..Default::default() })),
		};
		self.made.insert((me, tex), m);
		Some(m)
	}
	/// Puts an object of the file into the scene, with all its parts below it.
	#[allow(clippy::too_many_arguments)]
	fn place(&mut self, k: (usize, u32), m: Mat4, shown: bool, over: Option<(u32, Id<Object>)>, stem: &str, out: &mut Vec<Id<Object>>, deep: usize) -> Result<()> {
		ensure!(deep < 64, "object {} of the package is a part of itself", k.1);
		let Some(s) = self.shapes.get(&k).cloned() else {
			self.note(format!("object {} is named but not there", k.1));
			return Ok(());
		};
		let (inner, tool) = match over {
			Some((up, _)) => self.names.get(&(up, k.1)).cloned().unwrap_or_default(),
			None => self.names.get(&(k.1, 0)).cloned().unwrap_or_default(),
		};
		let title = |own: &str| if !inner.is_empty() { inner.clone() } else if !own.is_empty() { own.to_string() } else { stem.to_string() };
		let mut spawn = |me: &mut Self, mut o: Object, m: Mat4| {
			set_matrix(&mut o, m);
			o.parent = over.map_or(Id::NONE, |p| p.1);
			o.hide_render = !shown || tool;
			let id = me.doc.spawn(o, None);
			out.push(id);
			id
		};
		match s {
			Shape::Mesh(mesh, own) => {
				let (sc, ro, tr) = decompose(m);
				let mut data = mesh;
				// a sheared matrix is no location, rotation and scale: it goes into the points
				let even = Mat4::from_translation(tr) * Mat4::from_mat3(ro) * Mat4::from_scale(sc);
				let mut at = m;
				if !even.abs_diff_eq(m, 1e-4 * sc.abs().max_element().max(1.0)) {
					let mut x = self.doc.meshes.get(mesh).unwrap().clone();
					let l = Mat4::from_mat3(glam::Mat3::from_mat4(m));
					x.positions.make_mut().iter_mut().for_each(|p| *p = l.transform_point3(*p));
					data = self.doc.add(x);
					at = Mat4::from_translation(tr);
				}
				if tool {
					self.note(format!("{} is no part of the print but a tool of the slicer; it is hidden in renders", title(&own)));
				}
				spawn(self, Object::new(&title(&own), Some(data.into())), at);
			}
			// one part: no need for something above it
			Shape::Parts(l, own) if l.len() == 1 => {
				let (part, at) = l[0];
				let name = title(&own);
				if let Some(Shape::Mesh(_, n) | Shape::Parts(_, n)) = self.shapes.get_mut(&part)
					&& n.is_empty()
				{
					*n = name;
				}
				self.place(part, m * at, shown, over.or(None), stem, out, deep + 1)?;
			}
			Shape::Parts(l, own) => {
				let top = spawn(self, Object::new(&title(&own), None), m);
				for (part, at) in l {
					self.place(part, at, shown, Some((k.1, top)), stem, out, deep + 1)?;
				}
			}
		}
		Ok(())
	}
}
/// Colours of corners as those of points, when all corners of each point agree.
fn on_points(m: &Mesh, c: Vec<Vec4>) -> Attribute {
	let mut p = vec![Vec4::NAN; m.verts()];
	let same = m.corner_verts.iter().zip(&c).all(|(v, c)| {
		let p = &mut p[*v as usize];
		if p.is_nan() {
			*p = *c;
		}
		*p == *c
	});
	if !same {
		return Attribute { domain: Domain::Corner, data: AttrData::Vec4(c.into()) };
	}
	p.iter_mut().filter(|p| p.is_nan()).for_each(|p| *p = Vec4::ONE);
	Attribute { domain: Domain::Vertex, data: AttrData::Vec4(p.into()) }
}

#[cfg(test)]
mod tests {
	use super::*;

	const MM: Space = Space { y_up: false, scale: 0.001 };
	struct Pack(std::path::PathBuf);
	impl std::ops::Deref for Pack {
		type Target = std::path::Path;
		fn deref(&self) -> &Self::Target {
			&self.0
		}
	}
	impl Drop for Pack {
		fn drop(&mut self) {
			_ = std::fs::remove_file(&self.0);
		}
	}
	fn pack(name: &str, l: &[(&str, &str)]) -> Pack {
		let p = std::env::temp_dir().join(format!("r3d-3mf-{}-{name}.3mf", std::process::id()));
		std::fs::write(&p, crate::zip::print(&l.iter().map(|(n, t)| (n.to_string(), t.as_bytes().to_vec())).collect::<Vec<_>>(), true).unwrap()).unwrap();
		Pack(p)
	}
	const TETRA: &str = "<mesh><vertices><vertex x=\"0\" y=\"0\" z=\"0\"/><vertex x=\"10\" y=\"0\" z=\"0\"/><vertex x=\"0\" y=\"10\" z=\"0\"/><vertex x=\"0\" y=\"0\" z=\"10\"/></vertices><triangles><triangle v1=\"0\" v2=\"2\" v3=\"1\"/><triangle v1=\"0\" v2=\"1\" v3=\"3\"/><triangle v1=\"1\" v2=\"2\" v3=\"3\" PAINT/><triangle v1=\"0\" v2=\"3\" v3=\"2\"/></triangles></mesh>";

	/// The way slicers write: every part in a file of its own, names beside them.
	#[test]
	fn parts_in_other_files() {
		let part = format!("<model unit=\"millimeter\" xmlns=\"{CORE}\"><resources><object id=\"1\" type=\"model\">{TETRA}</object><object id=\"2\" type=\"model\">{TETRA}</object></resources><build/></model>").replace("PAINT", "");
		let root = format!("<?xml version=\"1.0\"?><model unit=\"millimeter\" xmlns=\"{CORE}\" xmlns:p=\"http://schemas.microsoft.com/3dmanufacturing/production/2015/06\" requiredextensions=\"p\"><resources><object id=\"8\" type=\"model\"><components><component p:path=\"/3D/Objects/o.model\" objectid=\"1\"/><component p:path=\"/3D/Objects/o.model\" objectid=\"2\" transform=\"1 0 0 0 1 0 0 0 1 0 0 20\"/></components></object></resources><build><item objectid=\"8\" transform=\"0 1 0 -1 0 0 0 0 1 100 50 0\"/><item objectid=\"8\" transform=\"2 0 0 0 2 0 0 0 2 0 0 0\"/></build></model>");
		let names = "<config><object id=\"8\"><metadata key=\"name\" value=\"Clip\"/><part id=\"1\" subtype=\"normal_part\"><metadata key=\"name\" value=\"Jaw\"/></part><part id=\"2\" subtype=\"negative_part\"><metadata key=\"name\" value=\"Hole\"/></part></object></config>";
		let p = pack("parts", &[("_rels/.rels", &format!("<Relationships xmlns=\"{RELS}\"><Relationship Target=\"/3D/3dmodel.model\" Id=\"a\" Type=\"{MODEL}\"/></Relationships>")), ("3D/3dmodel.model", &root), ("3D/Objects/o.model", &part), ("Metadata/model_settings.config", names)]);
		let mut d = Document::new();
		let (l, notes) = read(&mut d, &p, &MM).unwrap();
		let name = |i: usize| d.objects.get(l[i]).unwrap().name.clone();
		assert_eq!([name(0), name(1), name(2)], ["Clip", "Jaw", "Hole"]);
		assert_eq!((l.len(), d.meshes.len()), (6, 2), "what stands there twice is one mesh");
		assert!(notes.len() == 1 && notes[0].starts_with("Hole"), "{notes:?}");
		// turned by a quarter, then moved
		let w = d.world_matrix(l[2]);
		assert!((w.transform_point3(Vec3::new(0.01, 0.0, 0.0)) - Vec3::new(0.1, 0.06, 0.02)).length() < 1e-6, "{w}");
		let w = d.world_matrix(l[5]);
		assert!((w.transform_point3(Vec3::new(0.01, 0.0, 0.0)) - Vec3::new(0.02, 0.0, 0.04)).length() < 1e-6, "{w}");
	}
	#[test]
	fn units_shears_and_colours() {
		let t = TETRA.replace("PAINT", "pid=\"5\" p1=\"1\"");
		let root = format!("<model unit=\"inch\" xmlns=\"{CORE}\" xmlns:m=\"{LOOKS}\"><resources><basematerials id=\"4\"><base name=\"Steel\" displaycolor=\"#808080\"/></basematerials><m:colorgroup id=\"5\"><m:color color=\"#FF0000\"/><m:color color=\"#00FF0080\"/></m:colorgroup><object id=\"1\" name=\"A &amp; B\" pid=\"4\" pindex=\"0\">{t}</object></resources><build><item objectid=\"1\" transform=\"1 0 0 1 1 0 0 0 1 0 0 0\"/></build></model>");
		let p = pack("units", &[("3D/3dmodel.model", &root)]);
		let mut d = Document::new();
		let (l, _) = read(&mut d, &p, &MM).unwrap();
		let o = d.objects.get(l[0]).unwrap();
		assert_eq!(o.name, "A & B");
		let m = d.meshes.get(o.data_id().unwrap()).unwrap();
		// ten inches along Y are pushed ten inches along X
		assert!(m.positions.iter().any(|p| (o.basis().transform_point3(*p) - Vec3::new(0.254, 0.254, 0.0)).length() < 1e-5), "{:?}", m.positions);
		let looks: Vec<Look> = m.materials.iter().map(|i| look_of(&d, *i)).collect();
		assert_eq!([looks[0].name.as_str(), looks[1].name.as_str()], ["Steel", "#00FF0080"]);
		assert!((looks[0].base.x - 0.2159).abs() < 1e-3 && (looks[1].base.w - 0.502).abs() < 1e-3);
		assert_eq!(m.ints(attr::MATERIAL).unwrap()[..], [0, 0, 1, 0]);
	}
	#[test]
	fn odd_packages() {
		let t = TETRA.replace("PAINT", "");
		for (body, why) in [
			(format!("<object id=\"1\">{}</object>", t.replace("v3=\"1\"", "v3=\"9\"")), "names the point 9"),
			(format!("<object id=\"1\">{}</object>", t.replace("x=\"10\"", "x=\"ten\"")), "<vertex> without a proper x"),
			("<object id=\"1\"><components><component objectid=\"2\"/><component objectid=\"2\"/></components></object><object id=\"2\"><components><component objectid=\"1\"/><component objectid=\"1\"/></components></object>".into(), "part of itself"),
			(String::new(), "nothing in this package"),
		] {
			let p = pack("odd", &[("3D/3dmodel.model", &format!("<model xmlns=\"{CORE}\"><resources>{body}</resources><build><item objectid=\"1\"/></build></model>"))]);
			let e = read(&mut Document::new(), &p, &MM).map(|_| ()).unwrap_err();
			assert!(format!("{e:#}").contains(why), "{e:#}");
		}
		let p = pack("empty", &[("a.txt", "")]);
		assert!(format!("{:#}", read(&mut Document::new(), &p, &MM).map(|_| ()).unwrap_err()).contains("no model"));
	}
}
