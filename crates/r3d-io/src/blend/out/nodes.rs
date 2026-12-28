//! Node trees: the rules of data/nodes.txt read from right to left. A node begins as the one in the file with one of everything; its
//! sockets are those its settings ask for (data/blend_sockets.json). What has no counterpart hands on what comes in, and is told.
use super::super::file::At;
use super::super::make::{Ref, base};
use super::super::map::{self, Rule, fresh, rules};
use super::super::rna::{self, Got};
use super::super::trees::{Face, HIDDEN, LISTS, NO_VALUE, OFF, habit, kind_as, kind_word, pair};
use super::Out;
use glam::Vec3;
use r3d_core::defs::{self, Def, DefKind, PropDef, SocketKind};
use r3d_core::{DataRef, IfaceSocket, Modifier, Node, NodeGroup, NodeTree, TreeKind, Value};
use r3d_nodes::field::{items, partner};
use r3d_nodes::graph;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value as Json;
use std::sync::OnceLock;

/// What animation needs to know: which of their inputs one of ours is, and what they call a setting.
#[derive(Default)]
pub struct Sockets {
	pub inputs: FxHashMap<(DataRef, String, String), usize>,
	pub settings: FxHashMap<(DataRef, String, String), String>,
}
/// One of their nodes that is a certain node here.
struct Like {
	at: At<'static>,
	id: String,
	/// word of its data type, when the rule is for that one only
	word: String,
	rule: Option<&'static Rule>,
}
#[derive(Default)]
struct Book {
	kinds: FxHashMap<String, Vec<Like>>,
	sockets: FxHashMap<String, At<'static>>,
	/// sockets of a group by the name of their type
	face: FxHashMap<String, At<'static>>,
}
/// Which sockets a node has, by the words of some of its settings.
struct Ready {
	by: Vec<String>,
	/// is it an output, identifier, name, type
	sockets: Vec<(bool, String, String, String)>,
	on: FxHashMap<String, Vec<usize>>,
}
/// A node that has been written, with its sockets by our names.
struct Made {
	r: Ref,
	inputs: FxHashMap<String, Ref>,
	outputs: FxHashMap<String, Ref>,
}
const VIRTUAL: &str = "NodeSocketVirtual";

/// The group with one of every socket. Without it there is no writing trees of that kind.
pub fn zoo(kind: TreeKind) -> Option<&'static str> {
	match kind {
		TreeKind::Shader => Some("shader zoo"),
		TreeKind::Geometry => Some("geometry zoo"),
		_ => None,
	}
}
fn book(kind: TreeKind) -> &'static Book {
	static B: [OnceLock<Book>; 2] = [const { OnceLock::new() }; 2];
	B[(kind == TreeKind::Geometry) as usize].get_or_init(|| {
		let name = zoo(kind).expect("a kind of tree that can be written");
		let tree = |name: &str| base().ids("NT").find(|t| t.id() == name).expect("a tree in the file with one of everything");
		let (zoo, all) = (tree(name), tree(name.trim_end_matches(" zoo")));
		let mut b = Book::default();
		for n in all.list("nodes").into_iter().filter(|n| n.str("idname").ends_with("NodeGroup")).chain(zoo.list("nodes")).chain(all.list("nodes")) {
			let id = n.str("idname");
			for s in n.list("inputs").into_iter().chain(n.list("outputs")) {
				b.sockets.entry(s.str("idname")).or_insert(s);
			}
			// a rule may be for one data type only; what is left over is for the first of the others
			let words: Vec<&String> = rna::table().get(&id).and_then(|t| t.props.get("data_type")).and_then(|w| w[2].as_object()).map(|o| o.keys().collect()).unwrap_or_default();
			let (own, rest): (Vec<&String>, Vec<&String>) = words.into_iter().partition(|w| rules().get(&format!("{id}/{w}")).is_some());
			let mut l: Vec<String> = own.iter().map(|w| w.to_string()).collect();
			if own.is_empty() {
				l.push(String::new());
			} else {
				l.extend(rest.first().map(|w| w.to_string()));
			}
			for word in l {
				let (rule, here) = kind_as(&id, &word, kind);
				let l = b.kinds.entry(here).or_default();
				if !l.iter().any(|x| x.id == id && x.word == word) {
					l.push(Like { at: n, id: id.clone(), word, rule });
				}
			}
		}
		for i in zoo.pointers("tree_interface.root_panel.items_array", zoo.i("tree_interface.root_panel.items_num").max(0) as usize).into_iter().flatten() {
			b.face.entry(if i.has("socket_type") { i.str("socket_type") } else { "panel".into() }).or_insert(i);
		}
		b
	})
}
impl Book {
	/// Several of theirs may be the same here: one that has our name needs no rule; whole numbers are not enough.
	fn like(&self, kind: &str) -> Option<&Like> {
		let l = self.kinds.get(kind)?;
		l.iter().find(|x| x.rule.is_none()).or_else(|| l.iter().find(|x| x.id != "FunctionNodeInputIntVector"))
	}
}
fn ready(id: &str) -> Option<&'static Ready> {
	static T: OnceLock<FxHashMap<String, Ready>> = OnceLock::new();
	T.get_or_init(|| {
		let j: serde_json::Map<String, Json> = serde_json::from_str(include_str!("../../../data/blend_sockets.json")).expect("table of sockets");
		let s = |v: &Json| v.as_str().unwrap_or("").to_string();
		j.iter()
			.map(|(k, v)| {
				let list = |k: &str| v[k].as_array().into_iter().flatten();
				let on = v["on"].as_object().into_iter().flatten().flat_map(|(l, w)| w.as_array().into_iter().flatten().map(move |w| (s(w), l.split(' ').filter_map(|i| i.parse().ok()).collect())));
				(k.clone(), Ready { by: list("by").map(s).collect(), sockets: list("sockets").map(|x| (x[0] == "o", s(&x[1]), s(&x[2]), s(&x[3]))).collect(), on: on.collect() })
			})
			.collect()
	})
	.get(id)
}
fn idname(k: SocketKind) -> &'static str {
	use SocketKind as K;
	match k {
		K::Float | K::Any => "NodeSocketFloat",
		K::Int => "NodeSocketInt",
		K::Bool => "NodeSocketBool",
		K::Vector => "NodeSocketVector",
		K::Color => "NodeSocketColor",
		K::Rotation => "NodeSocketRotation",
		K::Matrix => "NodeSocketMatrix",
		K::String => "NodeSocketString",
		K::Shader | K::Volume => "NodeSocketShader",
		K::Geometry => "NodeSocketGeometry",
		K::Image => "NodeSocketImage",
		K::Object => "NodeSocketObject",
		K::Collection => "NodeSocketCollection",
		K::Material => "NodeSocketMaterial",
		K::Font => "NodeSocketFont",
		K::Sound => "NodeSocketSound",
		K::Menu => "NodeSocketMenu",
		K::Bundle => "NodeSocketBundle",
		K::Closure => "NodeSocketClosure",
	}
}
/// The number a kind has as a socket, or as an attribute.
fn number(k: SocketKind, attribute: bool) -> i64 {
	let k = if k == SocketKind::Any { SocketKind::Float } else if k == SocketKind::Volume { SocketKind::Shader } else { k };
	let (ty, prop) = if attribute { ("GeometryNodeInputNamedAttribute", "data_type") } else { ("GeometryNodeSwitch", "input_type") };
	let o = rna::table()[ty].props[prop][2].as_object().unwrap();
	let plain = |w: &str| w == k.name() || matches!(w, "boolean" | "rgba" | "float_color" | "float_vector" | "quaternion" | "float4x4");
	let mut l: Vec<(&String, i64)> = o.iter().filter(|(w, _)| kind_word(w) == Some(k)).filter_map(|(w, n)| Some((w, n.as_i64()?))).collect();
	l.sort_by_key(|x| !plain(x.0));
	l.first().map_or(0, |x| x.1)
}
/// Is this a socket out of a list somebody can add to?
fn listed(id: &str, ident: &str) -> bool {
	LISTS.iter().filter(|l| l.0 == id).any(|l| one_of(id, l.3, ident))
}
/// Is it out of the list whose sockets begin with this?
fn one_of(id: &str, prefix: &str, ident: &str) -> bool {
	match (id, ident) {
		("GeometryNodeViewer", "Geometry" | "Value") => true,
		("GeometryNodeCaptureAttribute", _) if ident == prefix => true,
		_ => ident.strip_prefix(prefix).and_then(|s| s.strip_prefix('_')).is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())),
	}
}
/// `storage>items` -> where the number of items and the next identifier are
fn beside(at: &str) -> (String, String) {
	let up = at.rsplit_once('.').map_or(String::new(), |(a, _)| format!("{a}."));
	(at.strip_suffix("items_array").map_or(format!("storage>{at}_num"), |h| format!("storage>{h}items_num")), format!("storage>{up}next_identifier"))
}
/// The name of a socket of a group in the file, by its number in our list.
pub fn socket_name(i: usize) -> String {
	format!("Socket_{}", i + 1)
}

impl Out<'_> {
	/// The nodes of a material, a world or a light: a tree that is a part of it.
	pub fn shader(&mut self, x: Ref, t: &NodeTree, of: DataRef) {
		let like = base().ids("MA").find(|a| a.id() == "Material").and_then(|a| a.ptr("nodetree")).expect("a material with nodes");
		let r = self.m.copy(&like, Some(x), &["nodes", "links"]);
		self.m.point(r, "owner_id", Some(x));
		self.m.point(x, "nodetree", Some(r));
		self.trees.insert(of, r);
		self.tree(r, t, of);
	}
	pub fn group(&mut self, x: Ref, g: &NodeGroup, of: DataRef) {
		if !g.description.is_empty() {
			self.m.text(x, "description", &g.description);
		}
		self.trees.insert(of, x);
		self.interface(x, &g.nodes);
		self.tree(x, &g.nodes, of);
	}
	fn tree(&mut self, x: Ref, t: &NodeTree, of: DataRef) {
		let place = self.doc.name_of(of).unwrap_or_default().to_string();
		let t = self.prepared(t, of);
		let mut made: FxHashMap<u32, Made> = FxHashMap::default();
		for n in &t.nodes {
			match self.node(x, &t, n, of, &place) {
				Some(m) => drop(made.insert(n.id, m)),
				None => {
					let label = if n.kind == "missing" { n.params.get("label").and_then(Value::as_str).unwrap_or("Missing Node").to_string() } else { defs::def(DefKind::Node, &n.kind).map_or(n.kind.clone(), |d| d.label.clone()) };
					self.lost.add(format!("the node {label} has no counterpart in the file; there the link goes past it"), &place);
				}
			}
		}
		for n in &t.nodes {
			if let (Some(m), Some(f)) = (made.get(&n.id), made.get(&n.frame)) {
				self.m.point(m.r, "parent", Some(f.r));
			}
		}
		// ---- links; one that comes out of a node that is not there comes from what went in
		let from = |l: &r3d_core::Link| {
			let mut l = l;
			for _ in 0..64 {
				if let Some(m) = made.get(&l.from) {
					return m.outputs.get(&l.from_socket).map(|s| (m.r, *s));
				}
				let n = t.node(l.from)?;
				let s = graph::sockets(self.doc, &t, n);
				let kind = s.outputs.iter().find(|o| o.name == l.from_socket).map(|o| o.kind);
				let into: Vec<_> = t.links.iter().filter(|k| k.to == n.id).collect();
				l = into.iter().find(|k| s.inputs.iter().any(|i| i.name == k.to_socket && Some(i.kind) == kind)).or(into.first())?;
			}
			None
		};
		let ends: Vec<Option<((Ref, Ref), (Ref, Ref), usize)>> = t.links.iter().map(|l| {
			let (a, m) = (from(l)?, made.get(&l.to)?);
			// where many arrive the first of ours has the highest number
			let many = t.links.iter().filter(|k| (k.to, &k.to_socket) == (l.to, &l.to_socket)).skip_while(|k| !std::ptr::eq(*k, l)).count();
			Some((a, (m.r, *m.inputs.get(&l.to_socket)?), many))
		}).collect();
		for (a, b, many) in ends.into_iter().flatten() {
			let k = self.m.fresh(x, "bNodeLink", 1);
			for (f, r) in [("fromnode", a.0), ("fromsock", a.1), ("tonode", b.0), ("tosock", b.1)] {
				self.m.point(k, f, Some(r));
			}
			self.m.num(k, "flag", 2);
			self.m.num(k, "multi_input_socket_index", many as f64);
			self.m.push(x, "links", k);
		}
	}

	/// The same tree with nodes for what is a matter of course here and not there.
	fn prepared(&self, t: &NodeTree, of: DataRef) -> NodeTree {
		let mut out = t.clone();
		let add = |out: &mut NodeTree, n: &Node, kind: &str, row: f32, f: &dyn Fn(&mut Node)| -> Option<u32> {
			let mut m = graph::new_node(kind).ok()?;
			f(&mut m);
			m.location = n.location - glam::Vec2::new(200.0, 60.0 + 40.0 * row);
			m.frame = n.frame;
			Some(out.add(m))
		};
		let outside = matches!(of.kind, r3d_core::DataKind::World | r3d_core::DataKind::Light);
		for n in &t.nodes {
			if n.kind == "curve_to_mesh" && defs::def(DefKind::Node, &n.kind).is_some_and(|d| d.get(&n.params, "use_radius") == Value::Bool(true)) {
				// the radius is what a Scale without a link is there
				let Some(r) = add(&mut out, n, "input_radius", 0.0, &|_| ()) else { continue };
				let scale = n.inputs.get("Scale").map_or(1.0, |v| v.f32());
				match t.input_link(n.id, "Scale") {
					None if scale == 1.0 => out.link(r, "Radius", n.id, "Scale", false),
					l => {
						let Some(m) = add(&mut out, n, "math", 1.0, &|m| {
							m.params.insert("operation".into(), "multiply".into());
							m.inputs.insert("B".into(), Value::Float(scale as f64));
						}) else { continue };
						out.link(r, "Radius", m, "A", false);
						if let Some(l) = l {
							out.link(l.from, &l.from_socket, m, "B", false);
						}
						out.link(m, "Value", n.id, "Scale", false);
					}
				}
			}
			if t.kind != TreeKind::Shader {
				continue;
			}
			for (row, s) in graph::sockets(self.doc, t, n).inputs.iter().enumerate().filter(|(_, s)| s.implicit && s.kind == SocketKind::Vector) {
				if t.input_link(n.id, &s.name).is_some() || !graph::visible(n, &s.show_if) {
					continue;
				}
				let held = n.inputs.get(&s.name).filter(|v| **v != Value::None);
				let theirs = habit(&n.kind, &s.name);
				if held.is_some() && held == theirs.as_ref() {
					continue;
				}
				let word = match held {
					Some(Value::Str(w)) => w.as_str(),
					Some(_) => "",
					None if outside => continue,
					None => match s.name.as_str() {
						"Vector" if n.kind == "tex_image" => continue,
						"Vector" => "object",
						// how far apart both ends of a highlight are says whether this matters
						"Tangent" if theirs.is_some() && ["Anisotropic", "Anisotropy"].iter().any(|k| t.input_link(n.id, k).is_some() || n.inputs.get(*k).is_some_and(|v| v.f32() != 0.0)) => "tangent",
						_ => continue,
					},
				};
				let row = row as f32;
				let from = match word {
					"" => {
						let c = held.unwrap().vec3();
						add(&mut out, n, "combine_xyz", row, &|m| m.inputs.extend([("X", c.x), ("Y", c.y), ("Z", c.z)].map(|(k, v)| (k.to_string(), Value::Float(v as f64))))).map(|m| (m, "Vector"))
					}
					"tangent" => add(&mut out, n, "tangent", row, &|_| ()).map(|m| (m, "Tangent")),
					"radial" => add(&mut out, n, "tangent", row, &|m| m.params.extend([("source".to_string(), "radial".into()), ("around_box".to_string(), Value::Bool(true))])).map(|m| (m, "Tangent")),
					w @ ("position" | "normal") => add(&mut out, n, "geometry", row, &|_| ()).map(|m| (m, if w == "normal" { "Normal" } else { "Position" })),
					w => add(&mut out, n, "tex_coord", row, &|_| ()).map(|m| (m, match w { "uv" => "UV", "generated" => "Generated", _ => "Object" })),
				};
				if let Some((m, o)) = from {
					out.link(m, o, n.id, &s.name, false);
				}
			}
		}
		out
	}

	fn node(&mut self, x: Ref, t: &NodeTree, n: &Node, of: DataRef, place: &str) -> Option<Made> {
		let (doc, b) = (self.doc, book(t.kind));
		let like = b.like(&n.kind)?;
		let d = defs::def(DefKind::Node, &n.kind)?;
		let label = fresh(&like.id).map(|f| f.label.clone()).filter(|l| !l.is_empty()).unwrap_or_else(|| d.label.clone());
		let r = self.m.copy(&like.at, Some(x), &["parent"]);
		self.m.push(x, "nodes", r);
		self.m.text(r, "name", &n.name);
		self.m.text(r, "label", &n.label);
		self.m.num(r, "identifier", n.id);
		self.m.nums(r, "location", n.location.to_array());
		if n.kind != "reroute" {
			self.m.num(r, "width", n.width);
		}
		self.m.bits(r, "flag", 512, n.mute);
		self.m.bits(r, "flag", 8, n.collapsed);
		let fed: FxHashSet<&str> = t.links.iter().filter(|l| l.to == n.id).map(|l| l.to_socket.as_str()).collect();
		let asked: FxHashSet<&str> = t.links.iter().filter(|l| l.from == n.id).map(|l| l.from_socket.as_str()).collect();

		// ---- settings
		let mut words: FxHashMap<String, String> = FxHashMap::default();
		let taken = self.adjust(r, like, n, &d, of, place, &label, &asked, &mut words);

		// ---- sockets
		let ours = graph::sockets(doc, t, n);
		let mut names: FxHashMap<(bool, String), String> = FxHashMap::default();
		self.available(x, r, b, like, &words);
		self.lists(x, r, b, like, t, n, &mut names);
		if let Some((g, inside)) = match n.kind.as_str() {
			"group" => doc.node_groups.get(n.group).map(|g| (&g.nodes, false)),
			"group_input" | "group_output" => Some((t, true)),
			_ => None,
		} {
			let mut sides = [Vec::new(), Vec::new()];
			for (i, s) in g.interface.iter().enumerate() {
				// inside of the group its inputs come out
				let out = s.output != inside;
				if inside && (n.kind == "group_input") == s.output {
					continue;
				}
				names.insert((out, socket_name(i)), s.name.clone());
				sides[out as usize].extend(self.socket(x, b, SocketKind::from_name(&s.kind).unwrap_or_default(), &socket_name(i), &s.name, out));
			}
			for (at, mut l) in ["inputs", "outputs"].into_iter().zip(sides) {
				l.extend(self.m.list(r, at).into_iter().filter(|s| self.m.text_of(*s, "idname") == VIRTUAL));
				self.m.relist(r, at, &l);
			}
		} else if n.kind == "group" {
			self.m.clear(r, "inputs");
			self.m.clear(r, "outputs");
		}
		if n.kind == "group" {
			let g = self.give_id(n.group);
			self.m.point(r, "id", g);
		}
		if n.kind == "reroute" || n.kind == "implicit_conversion" {
			let kind = ours.outputs.first().map(|s| s.kind).filter(|k| *k != SocketKind::Any).unwrap_or(SocketKind::Color);
			let kind = if b.sockets.contains_key(idname(kind)) { kind } else { SocketKind::Color };
			self.m.text(r, "storage>type_idname", idname(kind));
			for (at, out) in [("inputs", false), ("outputs", true)] {
				let name = if n.kind != "reroute" { "Value" } else if out { "Output" } else { "Input" };
				let l: Vec<Ref> = self.socket(x, b, kind, name, name, out).into_iter().collect();
				self.m.relist(r, at, &l);
			}
		}
		let mut made = Made { r, inputs: FxHashMap::default(), outputs: FxHashMap::default() };
		let known = |out: bool| {
			let names = &names;
			move |ident: &str| names.get(&(out, ident.to_string())).cloned().or_else(|| like.rule.and_then(|r| if out { r.outputs.get(ident) } else { r.inputs.get(ident) }).cloned())
		};
		let faces = |me: &Self, l: &[Ref]| l.iter().map(|s| Face { ident: me.m.text_of(*s, "identifier"), name: me.m.text_of(*s, "name"), idname: me.m.text_of(*s, "idname"), off: me.m.num_of(*s, "flag") as i64 & OFF != 0 }).collect::<Vec<_>>();
		let (inputs, outputs) = (self.m.list(r, "inputs"), self.m.list(r, "outputs"));
		let theirs = faces(self, &inputs);
		let asleep: FxHashSet<String> = theirs.iter().filter(|f| f.off).map(|f| f.name.clone()).collect();
		for (i, (s, k)) in inputs.iter().zip(pair(&theirs, &ours.inputs, known(false), false)).enumerate() {
			let Some(o) = k.map(|k| &ours.inputs[k]).filter(|_| theirs[i].idname != VIRTUAL && !taken.iter().any(|t| t.0 == theirs[i].ident)) else { continue };
			made.inputs.insert(o.name.clone(), *s);
			self.sockets.inputs.insert((of, n.name.clone(), o.name.clone()), i);
			self.m.bits(*s, "flag", HIDDEN, n.hidden.contains(&o.name));
			let own = n.inputs.get(&o.name);
			// what comes in by itself is no value
			if o.implicit && own.is_none_or(|v| matches!(v, Value::None | Value::Str(_))) && o.kind != SocketKind::String {
				if n.kind == "group" {
					self.m.bits(*s, "flag", NO_VALUE, true);
				}
				continue;
			}
			let v = own.unwrap_or(&o.default).clone();
			let menu = if theirs[i].idname == "NodeSocketMenu" { self.menu(t, n, &o.name, &theirs[i].ident, 0) } else { vec![] };
			if !self.hold(*s, &v, &menu) && !fed.contains(o.name.as_str()) && v != o.default {
				self.lost.add(format!("the value of {} of {label} has no place in the file", o.name), place);
			}
		}
		for (ident, p) in &taken {
			let v = d.get(&n.params, &p.name);
			let Some(i) = theirs.iter().position(|f| f.ident == *ident) else {
				if v != p.default {
					self.lost.add(format!("{} of {label} has no place in the file", p.label), place);
				}
				continue;
			};
			self.sockets.inputs.insert((of, n.name.clone(), p.name.clone()), i);
			if n.exposed.contains(&p.name) {
				made.inputs.insert(p.name.clone(), inputs[i]);
			}
			let menu = if theirs[i].idname == "NodeSocketMenu" { self.menu(t, n, &p.name, ident, 0) } else { vec![] };
			if !self.hold(inputs[i], &v, &menu) && v != p.default {
				self.lost.add(format!("{} \"{}\" of {label} does not exist in the file", p.label, v.as_str().unwrap_or("?")), place);
			}
		}
		let theirs = faces(self, &outputs);
		for (i, (s, k)) in outputs.iter().zip(pair(&theirs, &ours.outputs, known(true), false)).enumerate() {
			if let Some(o) = k.map(|k| &ours.outputs[k]).filter(|_| theirs[i].idname != VIRTUAL) {
				made.outputs.insert(o.name.clone(), *s);
				self.m.bits(*s, "flag", HIDDEN, n.hidden.iter().any(|h| h.strip_prefix('>') == Some(&o.name)));
			}
		}
		for s in ours.inputs.iter().filter(|s| !made.inputs.contains_key(&s.name) && !taken.iter().any(|t| t.1.name == s.name)) {
			let changed = n.inputs.get(&s.name).is_some_and(|v| *v != s.default && *v != Value::None) && graph::visible(n, &s.show_if);
			// one that is only switched off has no effect here either
			if (changed || fed.contains(s.name.as_str())) && !asleep.contains(&s.name) {
				self.lost.add(format!("the input {} of {label} has no place in the file", s.name), place);
			}
		}
		for s in ours.outputs.iter().filter(|s| !made.outputs.contains_key(&s.name) && asked.contains(s.name.as_str())) {
			self.lost.add(format!("the output {} of {label} has no place in the file", s.name), place);
		}
		if made.inputs.is_empty() && made.outputs.is_empty() && !(asked.is_empty() && fed.is_empty()) && n.kind != "group" {
			self.m.wrong.push(format!("{} without sockets", like.id));
		}
		Some(made)
	}

	/// A socket on its own.
	fn socket(&mut self, x: Ref, b: &Book, kind: SocketKind, ident: &str, name: &str, out: bool) -> Option<Ref> {
		let like = b.sockets.get(idname(kind)).or_else(|| b.sockets.get("NodeSocketFloat"))?;
		self.socket_like(x, like, ident, name, out)
	}
	fn socket_like(&mut self, x: Ref, like: &At<'static>, ident: &str, name: &str, out: bool) -> Option<Ref> {
		let s = self.m.copy(like, Some(x), &["prop", "link"]);
		self.m.text(s, "identifier", ident);
		self.m.text(s, "name", name);
		self.m.num(s, "in_out", if out { 2 } else { 1 });
		self.m.num(s, "limit", if out { 4095 } else { 1 });
		self.m.bits(s, "flag", OFF | HIDDEN | NO_VALUE, false);
		Some(s)
	}
	/// Sockets that are there with these settings; the others are switched off, or missing where nodes make them on demand.
	fn available(&mut self, x: Ref, r: Ref, b: &Book, like: &Like, words: &FxHashMap<String, String>) {
		let Some(t) = ready(&like.id) else { return };
		let table = rna::table().get(&like.id);
		let key: Vec<String> = t.by.iter().map(|q| words.get(q).cloned().or_else(|| match rna::read(&like.at, table?.props.get(q)?)? { Got::Word(w) => Some(w), Got::Bool(b) => Some(b.to_string()), _ => None }).unwrap_or_default()).collect();
		let Some(on) = t.on.get(&key.join(",")) else { return };
		for (at, out) in [("inputs", false), ("outputs", true)] {
			let have: Vec<(Ref, String, String)> = self.m.list(r, at).into_iter().map(|s| (s, self.m.text_of(s, "identifier"), self.m.text_of(s, "idname"))).collect();
			let want: Vec<_> = on.iter().map(|i| &t.sockets[*i]).filter(|s| s.0 == out && s.3 != VIRTUAL && !listed(&like.id, &s.1)).collect();
			let same = |h: &(Ref, String, String), w: &(bool, String, String, String)| h.1 == w.1 && h.2 == w.3;
			if want.iter().all(|w| have.iter().any(|h| same(h, w))) {
				for h in have.iter().filter(|h| h.2 != VIRTUAL && !listed(&like.id, &h.1)) {
					self.m.bits(h.0, "flag", OFF, !want.iter().any(|w| same(h, w)));
				}
				continue;
			}
			let mut l = Vec::new();
			for w in &want {
				let s = match have.iter().find(|h| same(h, w)) {
					Some(h) => Some(h.0),
					None => b.sockets.get(&w.3).and_then(|like| self.socket_like(x, like, &w.1, &w.2, out)),
				};
				if let Some(s) = s {
					self.m.bits(s, "flag", OFF, false);
					l.push(s);
				}
			}
			l.extend(have.iter().filter(|h| h.2 == VIRTUAL || listed(&like.id, &h.1)).map(|h| h.0));
			self.m.relist(r, at, &l);
		}
	}
	/// Sockets somebody has added, and both ends of a zone.
	#[allow(clippy::too_many_arguments)]
	fn lists(&mut self, x: Ref, r: Ref, b: &Book, like: &Like, t: &NodeTree, n: &Node, names: &mut FxHashMap<(bool, String), String>) {
		let last = n.kind.replace("_input", "_output");
		let first = like.at.has("storage>output_node_id");
		let end = if first { partner(t, n, &last) } else { Some(n) };
		let Some(end) = end else { return };
		if first {
			self.m.num(r, "storage>output_node_id", end.id);
		}
		let of = if first { book(t.kind).like(&last).map_or("", |l| l.id.as_str()) } else { like.id.as_str() };
		let Some(d) = defs::def(DefKind::Node, &end.kind) else { return };
		let mut l: Vec<(String, SocketKind)> = Vec::new();
		let mut given: Vec<String> = Vec::new();
		for (id, param, at, prefix, side) in LISTS.iter().filter(|l| l.0 == of) {
			let typed = d.prop("data_type").map(|_| SocketKind::from_name(d.get(&end.params, "data_type").as_str().unwrap_or("")).unwrap_or_default());
			if !param.is_empty() {
				let v = d.get(&end.params, param);
				l = if *param == "count" { (0..v.as_i64().unwrap_or(2).clamp(1, 256)).map(|i| (i.to_string(), typed.unwrap_or_default())).collect() } else { items(&v) };
				// the first geometry has a socket of its own here
				if *prefix == "Generation" || *id == "GeometryNodeBake" || *id == "GeometryNodeViewer" {
					l.insert(0, ("Geometry".into(), SocketKind::Geometry));
				}
				given = match &v {
					Value::List(v) => v.iter().map(|i| if let Value::List(i) = i { i.get(2).and_then(Value::as_str).unwrap_or("").to_string() } else { String::new() }).collect(),
					_ => vec![],
				};
			}
			if !first && !param.is_empty() {
				let path = format!("storage>{at}");
				let (count, next) = beside(at);
				let array = self.m.fresh_at(r, &path, l.len());
				self.m.num(r, &count, l.len() as f64);
				self.m.num(r, &next, l.len() as f64);
				for (i, (name, kind)) in l.iter().enumerate() {
					let Some(y) = array.map(|a| self.m.nth(a, i)) else { continue };
					self.m.num(y, "identifier", i as f64);
					if *id == "GeometryNodeClosureToList" {
						self.m.num(y, "structure_type", 1);
					}
					if self.m.has(y, "name") {
						self.m.text(y, "name", name);
					}
					if self.m.has(y, "socket_type") {
						self.m.num(y, "socket_type", number(*kind, false) as f64);
					} else if self.m.has(y, "data_type") {
						self.m.num(y, "data_type", number(*kind, *id != "GeometryNodeFieldToGrid") as f64);
					}
				}
			}
			// which end of a zone wears them
			let here = match (*id, *prefix, *side) {
				("GeometryNodeRepeatOutput" | "GeometryNodeSimulationOutput", ..) => true,
				(_, "Input", _) | (.., 'x') => first,
				_ => !first,
			};
			if !here {
				continue;
			}
			for (at, out) in [("inputs", false), ("outputs", true)] {
				if out && *side == 'i' || !out && matches!(side, 'o' | 'x') {
					continue;
				}
				let old: Vec<Ref> = self.m.list(r, at);
				let mut keep = Vec::new();
				let mut more = Vec::new();
				for (k, (name, kind)) in l.iter().enumerate() {
					let ident = match (k, *id) {
						(0 | 1, "GeometryNodeViewer") => ["Geometry", "Value"][k].to_string(),
						(0, "GeometryNodeCaptureAttribute") => prefix.to_string(),
						_ => format!("{prefix}_{k}"),
					};
					let kind = match (*id, out) { ("GeometryNodeMenuSwitch", true) => SocketKind::Bool, ("GeometryNodeMenuSwitch", _) => typed.unwrap_or_default(), _ => *kind };
					names.insert((out, ident.clone()), if *prefix == "Generation" && k == 0 && out { "Generated Geometry".into() } else { name.clone() });
					more.extend(self.socket(x, b, kind, &ident, name, out));
					if *id == "ShaderNodeRaycast" && kind == SocketKind::Color {
						names.insert((out, format!("{ident}_Alpha")), format!("{name} Alpha"));
						more.extend(self.socket(x, b, SocketKind::Float, &format!("{ident}_Alpha"), "Alpha", out));
					}
				}
				// they stand in front of the empty socket of their part
				let part = match *prefix { "Main" => "__extend__main", "Generation" => "__extend__generation", _ => "__extend__" };
				for s in old {
					let ident = self.m.text_of(s, "identifier");
					if ident == part {
						keep.append(&mut more);
					}
					if !one_of(id, prefix, &ident) {
						keep.push(s);
					}
				}
				keep.append(&mut more);
				self.m.relist(r, at, &keep);
			}
			if *id == "ShaderNodeRaycast" {
				// the names of the attributes come in
				let mut l: Vec<Ref> = self.m.list(r, "inputs");
				let end = l.iter().position(|s| self.m.text_of(*s, "idname") == VIRTUAL).unwrap_or(l.len());
				let more: Vec<Ref> = given.iter().enumerate().filter_map(|(k, a)| {
					let s = self.socket(x, b, SocketKind::String, &format!("Value_{k}"), "Name", false)?;
					self.hold(s, &a.as_str().into(), &[]);
					Some(s)
				}).collect();
				l.splice(end..end, more);
				self.m.relist(r, "inputs", &l);
			}
		}
	}

	/// Settings. What is an input there is given back: its identifier and our setting.
	#[allow(clippy::too_many_arguments)]
	fn adjust(&mut self, r: Ref, like: &Like, n: &Node, d: &Def, of: DataRef, place: &str, label: &str, asked: &FxHashSet<&str>, words: &mut FxHashMap<String, String>) -> Vec<(String, PropDef)> {
		let empty = serde_json::Map::new();
		let table = rna::table().get(&like.id).map_or(&empty, |t| &t.props);
		if !like.word.is_empty() {
			self.choose(r, &like.id, "data_type", &like.word);
			words.insert("data_type".into(), like.word.clone());
		}
		let done = self.special(r, like, n, d, place, asked, words);
		let mut taken = Vec::new();
		for p in &d.props {
			if p.name == "zone" || done.contains(&p.name.as_str()) || LISTS.iter().any(|l| l.0 == like.id && l.1 == p.name) {
				continue;
			}
			if let Some((_, ident)) = like.rule.and_then(|r| r.take.iter().find(|t| t.0 == p.name)) {
				taken.push((ident.clone(), p.clone()));
				continue;
			}
			let v = d.get(&n.params, &p.name);
			let shown = graph::visible(n, &p.show_if);
			if let Some((_, w)) = like.rule.and_then(|r| r.fix.iter().find(|f| f.0 == p.name)) {
				let same = match &v { Value::Bool(b) => b.to_string() == *w, Value::Str(s) => s == w, _ => true };
				if !same && shown {
					self.lost.add(format!("{} of {label} is always {} in the file", p.label, match w.as_str() { "true" => "on", "false" => "off", w => w }), place);
				}
				continue;
			}
			let theirs = like.rule.and_then(|r| r.set.get(&p.name)).unwrap_or(&p.name);
			let q = table.get_key_value(theirs).or_else(|| {
				let (a, b) = (format!("_{}", p.name), format!("{}_", p.name));
				let mut l = table.iter().filter(|(k, _)| !k.starts_with("active_") && (k.ends_with(&a) || k.starts_with(&b)));
				l.next().filter(|_| l.next().is_none())
			});
			let ok = match q {
				Some((q, w)) => {
					self.sockets.settings.insert((of, n.name.clone(), p.name.clone()), q.clone());
					match self.said(like.rule, p, w, &v) {
						Some(g) => {
							match &g {
								Got::Word(w) => drop(words.insert(q.clone(), w.clone())),
								Got::Bool(b) => drop(words.insert(q.clone(), b.to_string())),
								_ => {}
							}
							self.m.put(r, w, &g)
						}
						None => false,
					}
				}
				None => false,
			};
			if !ok && v != p.default && shown {
				let what = match &v { Value::Str(s) if !s.is_empty() => format!("{} \"{s}\"", p.label), _ => p.label.clone() };
				self.lost.add(format!("{what} of {label} has no place in the file"), place);
			}
		}
		taken
	}
	/// One of our values in their words.
	fn said(&mut self, rule: Option<&Rule>, p: &PropDef, w: &Json, v: &Value) -> Option<Got> {
		Some(match (w[1].as_str()?, v) {
			("e", Value::Str(s)) => {
				let o = w[2].as_object()?;
				let is = |k: &str| if p.options.is_empty() { k == s } else { rules().word(rule, p, k).as_deref() == Some(s) };
				// a vector is a float_vector rather than a float2, a colour not one of bytes
				Got::Word(o.keys().filter(|k| is(k)).min_by_key(|k| (*k != s, !k.contains("float"), k.ends_with(|c: char| c.is_ascii_digit())))?.clone())
			}
			("s", Value::Str(s)) => Got::Words(match s.as_str() { "both" => w[2].as_object()?.keys().cloned().collect(), "none" => vec![], s => vec![s.to_string()] }),
			("b", Value::Str(s)) => Got::Bool(s == "true"),
			("p", Value::Ref(k)) => {
				let x = self.give(*k)?;
				Got::Ref(self.m.address(x))
			}
			("p", Value::None) => Got::Ref(0),
			_ => self.got(v)?,
		})
	}
	/// What is not a plain setting there. The names of what has been written are given back.
	#[allow(clippy::too_many_arguments)]
	fn special(&mut self, r: Ref, like: &Like, n: &Node, d: &Def, place: &str, asked: &FxHashSet<&str>, words: &mut FxHashMap<String, String>) -> Vec<&'static str> {
		let get = |k: &str| d.get(&n.params, k);
		let id = like.id.as_str();
		let first = |me: &Self| me.m.list(r, "outputs").first().copied();
		match n.kind.as_str() {
			"value" | "rgb" if id != "FunctionNodeInputColor" => {
				let k = if n.kind == "rgb" { "color" } else { "value" };
				if let Some(s) = first(self) {
					self.hold(s, &get(k), &[]);
				}
				vec![k]
			}
			"normal" => {
				if let Some(s) = first(self) {
					self.hold(s, &get("direction"), &[]);
				}
				vec!["direction"]
			}
			"input_vector" => {
				self.m.nums(r, "storage>vector", get("value").vec3().to_array());
				vec!["value"]
			}
			"input_string" => {
				self.m.text(r, "storage>string", get("value").as_str().unwrap_or(""));
				vec!["value"]
			}
			"implicit_conversion" => vec!["data_type"],
			"output_world" | "output_light" => {
				self.m.bits(r, "flag", 64, get("active") == Value::Bool(true));
				vec!["active"]
			}
			"tex_wave" => {
				let v = get("direction");
				let w = v.as_str().unwrap_or("x");
				let rings = get("type").as_str() == Some("rings");
				if !self.choose(r, id, if rings { "rings_direction" } else { "bands_direction" }, w) {
					self.lost.add(format!("the direction {w} of a wave does not exist in the file"), place);
				}
				vec!["direction"]
			}
			"geometry" => {
				if get("tangent").as_str() != Some("radial") && asked.contains("Tangent") {
					self.lost.add("the tangent of Geometry goes round the middle there, not along the UV map".into(), place);
				}
				vec!["tangent"]
			}
			"curve_to_mesh" => vec!["use_radius"],
			"tangent" => {
				if get("source").as_str() == Some("radial") && get("around_box") != Value::Bool(true) {
					self.lost.add("a round tangent goes round the middle of the box of the mesh there".into(), place);
				}
				vec!["around_box"]
			}
			"tex_sky" => {
				let (e, a) = (get("sun_elevation").f32(), get("sun_rotation").f32());
				self.m.nums(r, "storage>sun_direction[0]", [e.cos() * a.sin(), e.cos() * a.cos(), e.sin()]);
				vec![]
			}
			"normal_map" => {
				self.choose(r, id, "convention", if get("flip_green") == Value::Bool(true) { "directx" } else { "opengl" });
				vec!["flip_green"]
			}
			"tex_ies" => {
				let t = get("text").as_ref();
				let x = t.and_then(|t| self.give(t));
				self.m.point(r, "id", x);
				self.choose(r, id, "mode", if x.is_some() { "internal" } else { "external" });
				if let Some(p) = get("path").as_str() {
					let p = self.there(p);
					self.m.text(r, "storage>filepath", &p);
				}
				words.insert("mode".into(), if x.is_some() { "internal" } else { "external" }.into());
				vec!["text", "path"]
			}
			"tex_image" | "tex_environment" if like.rule.is_none_or(|r| r.take.is_empty()) => {
				let i = get("image").as_ref().and_then(|i| self.give(i));
				self.m.point(r, "id", i);
				vec!["image"]
			}
			"color_ramp" => {
				let Some(b) = self.m.part(r, "storage") else { return vec![] };
				let l = match get("stops") { Value::List(l) => l, _ => vec![] };
				if l.len() > 32 {
					self.lost.add("a colour ramp keeps its first 32 colours".into(), place);
				}
				let l = &l[..l.len().min(32)];
				self.m.num(b, "tot", l.len() as f64);
				self.m.num(b, "cur", 0);
				for (i, s) in l.iter().enumerate() {
					let v: Vec<f64> = if let Value::List(s) = s { s.iter().filter_map(Value::as_f64).collect() } else { vec![] };
					for (f, v) in ["pos", "r", "g", "b", "a"].iter().zip(v.into_iter().chain([1.0; 5])) {
						self.m.num(b, &format!("data[{i}].{f}"), v);
					}
					self.m.num(b, &format!("data[{i}].cur"), i as f64);
				}
				let pick = |k: &str, l: &[&str]| l.iter().position(|w| get(k).as_str() == Some(w)).unwrap_or(0) as f64;
				self.m.num(b, "ipotype", pick("interpolation", &["linear", "ease", "b_spline", "cardinal", "constant"]));
				self.m.num(b, "color_mode", pick("mode", &["rgb", "hsv", "hsl"]));
				self.m.num(b, "ipotype_hue", pick("hue", &["near", "far", "cw", "ccw"]));
				vec!["stops", "interpolation", "mode", "hue"]
			}
			"rgb_curves" | "vector_curves" | "float_curve" => {
				let names: &'static [&'static str] = match n.kind.as_str() { "rgb_curves" => &["red", "green", "blue", "combined"], "vector_curves" => &["x", "y", "z"], _ => &["curve"] };
				for (i, name) in names.iter().enumerate() {
					self.drawn(r, i, &get(name), if n.kind == "vector_curves" { -1.0 } else { 0.0 }, place);
				}
				if self.m.has(r, "storage>flag") {
					self.m.bits(r, "storage>flag", 16, get("extend") == Value::Bool(true));
				}
				if n.kind == "float_curve" && get("extend") == Value::Bool(true) {
					self.lost.add("a float curve stays level past its ends in the file".into(), place);
				}
				[names, &["extend"]].concat()
			}
			_ => vec![],
		}
	}
	/// One line of a curve node.
	fn drawn(&mut self, r: Ref, i: usize, v: &Value, lo: f32, place: &str) {
		let Value::List(l) = v else { return };
		// points: across, up, and what their handles do
		let mut p: Vec<[f32; 3]> = l.iter().filter_map(|p| if let Value::List(p) = p { Some([p.first()?.f32(), p.get(1)?.f32(), p.get(2).map_or(0.0, |k| k.f32().round())]) } else { None }).collect();
		p.sort_by(|a, b| a[0].total_cmp(&b[0]));
		if p.len() < 2 {
			return;
		}
		if p.iter().all(|p| p[2] < 1.5) && p.len() > 2 {
			// a curve that never overshoots: nearly what handles do that stay between their neighbours
			for q in &mut p {
				q[2] = if q[2] == 1.0 { 1.0 } else { 3.0 };
			}
			let list = |p: &[[f32; 3]]| Value::List(p.iter().map(|p| Value::List(p.iter().map(|v| Value::Float(*v as f64)).collect())).collect());
			let (a, b) = (r3d_nodes::tex::Curve::new(v, lo, 1.0), r3d_nodes::tex::Curve::new(&list(&p), lo, 1.0));
			let far = a.table.iter().zip(&b.table).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
			if far > 0.01 {
				self.lost.add(format!("a curve bends up to {far:.2} away from here in the file"), place);
			}
		}
		let Some(c) = self.m.part(r, &format!("storage>cm[{i}]")) else { return };
		let Some(a) = self.m.fresh_at(c, "curve", p.len()) else { return };
		self.m.num(c, "totpoint", p.len() as f64);
		for (k, q) in p.iter().enumerate() {
			let y = self.m.nth(a, k);
			self.m.num(y, "x", q[0]);
			self.m.num(y, "y", q[1]);
			self.m.num(y, "flag", match q[2] as i64 { 1 => 2, 3 => 4, _ => 0 });
		}
		// worked out again when the file is read
		for t in ["table", "premultable"] {
			self.m.point(c, t, None);
		}
	}

	// ---- values
	/// The value of a socket nothing is plugged into. `menu`: the numbers of our words. False: it has no place there.
	fn hold(&mut self, s: Ref, v: &Value, menu: &[(i64, String)]) -> bool {
		match self.m.part(s, "default_value") {
			Some(p) => self.hold_in(p, v, menu),
			None => *v == Value::None,
		}
	}
	fn hold_in(&mut self, p: Ref, v: &Value, menu: &[(i64, String)]) -> bool {
		let one = v.as_f64().unwrap_or_else(|| (v.vec3().element_sum() / 3.0) as f64);
		match (self.m.name(p), v) {
			("bNodeSocketValueMenu", Value::Str(s)) => match menu.iter().find(|w| w.1 == *s) {
				Some(w) => self.m.num(p, "value", w.0 as f64),
				None => return s.is_empty(),
			},
			("bNodeSocketValueString", Value::Str(s)) => self.m.text(p, "value", s),
			("bNodeSocketValueObject" | "bNodeSocketValueImage" | "bNodeSocketValueCollection" | "bNodeSocketValueMaterial" | "bNodeSocketValueFont" | "bNodeSocketValueSound", Value::Ref(_) | Value::None) => {
				let x = v.as_ref().and_then(|k| self.give(k));
				self.m.point(p, "value", x);
				return x.is_some() || *v == Value::None;
			}
			(_, Value::Str(_) | Value::Ref(_) | Value::None | Value::Map(_)) => return *v == Value::None,
			("bNodeSocketValueFloat", _) => self.m.num(p, "value", one),
			("bNodeSocketValueInt" | "bNodeSocketValueBoolean", _) => self.m.num(p, "value", if self.m.name(p).ends_with("Int") { one.round() } else { (one != 0.0) as u8 as f64 }),
			("bNodeSocketValueVector", _) => self.m.nums(p, "value", v.vec3().to_array()),
			("bNodeSocketValueRotation", _) => self.m.nums(p, "value_euler", v.vec3().to_array()),
			("bNodeSocketValueRGBA", _) => self.m.nums(p, "value", v.vec4().to_array()),
			_ => return false,
		}
		true
	}
	/// Numbers and our words of a menu among the inputs of a node; one that only hands on asks who gets it.
	fn menu(&self, t: &NodeTree, n: &Node, input: &str, ident: &str, deep: usize) -> Vec<(i64, String)> {
		if deep > 32 {
			return vec![];
		}
		if n.kind == "menu_switch" && input == "Menu" {
			let d = defs::def(DefKind::Node, &n.kind).unwrap();
			return items(&d.get(&n.params, "items")).into_iter().enumerate().map(|(i, w)| (i as i64, w.0)).collect();
		}
		if n.kind == "group" {
			return self.doc.node_groups.get(n.group).map(|g| self.menu_of(&g.nodes, input, deep + 1)).unwrap_or_default();
		}
		if zoo(t.kind).is_none() {
			return vec![];
		}
		if let (Some(like), Some(d)) = (book(t.kind).like(&n.kind), defs::def(DefKind::Node, &n.kind))
			&& let Some(f) = fresh(&like.id)
		{
			let own = like.rule.and_then(|r| r.take.iter().find(|t| t.0 == input)).map_or(ident, |t| t.1.as_str());
			let l: Vec<(i64, String)> = match d.prop(input) {
				Some(p) if !p.options.is_empty() => {
					// `Vector` before `4D Vector`
					let mut l: Vec<(i64, String)> = f.menu(own).collect();
					l.sort_by_key(|w| w.1.starts_with(|c: char| c.is_ascii_digit()));
					l.into_iter().filter_map(|(k, w)| Some((k, rules().word(like.rule, p, &w)?))).collect()
				}
				_ => f.menu(own).collect(),
			};
			if !l.is_empty() {
				return l;
			}
		}
		graph::sockets(self.doc, t, n).outputs.iter().filter(|o| o.kind == SocketKind::Menu || n.kind == "reroute").map(|o| self.offers(t, n.id, &o.name, deep + 1)).find(|l| !l.is_empty()).unwrap_or_default()
	}
	/// Words of whoever takes an output.
	fn offers(&self, t: &NodeTree, id: u32, output: &str, deep: usize) -> Vec<(i64, String)> {
		t.links.iter().filter(|l| l.from == id && l.from_socket == output).filter_map(|l| Some(self.menu(t, t.node(l.to)?, &l.to_socket, &l.to_socket, deep + 1))).find(|l| !l.is_empty()).unwrap_or_default()
	}
	/// The same for an input of a group.
	fn menu_of(&self, t: &NodeTree, input: &str, deep: usize) -> Vec<(i64, String)> {
		t.nodes.iter().filter(|n| n.kind == "group_input").map(|n| self.offers(t, n.id, input, deep)).find(|l| !l.is_empty()).unwrap_or_default()
	}

	// ---- the face of a group
	fn interface(&mut self, x: Ref, t: &NodeTree) {
		let b = book(t.kind);
		let mut next = t.interface.len() as i64 + 1;
		let items = self.panel(x, b, t, "", &mut next);
		self.m.point_all(x, "tree_interface.root_panel.items_array", &items);
		self.m.num(x, "tree_interface.root_panel.items_num", items.len() as f64);
		self.m.num(x, "tree_interface.next_uid", next as f64);
		self.m.num(x, "tree_interface.active_index", 0);
	}
	/// Sockets under one heading, then the headings below it.
	fn panel(&mut self, x: Ref, b: &Book, t: &NodeTree, path: &str, next: &mut i64) -> Vec<Option<Ref>> {
		let mut out: Vec<Option<Ref>> = Vec::new();
		for (i, s) in t.interface.iter().enumerate().filter(|(_, s)| s.panel == path) {
			let kind = SocketKind::from_name(&s.kind).unwrap_or_default();
			let like = b.face.get(idname(kind)).or_else(|| b.face.get("NodeSocketFloat")).expect("a number among the sockets of a group");
			let y = self.m.copy(like, Some(x), &[]);
			self.iface(y, t, i, s, kind);
			out.push(Some(y));
		}
		let mut heads: Vec<&str> = Vec::new();
		for s in &t.interface {
			let below = if path.is_empty() { Some(s.panel.as_str()) } else { s.panel.strip_prefix(path).and_then(|p| p.strip_prefix('/')) };
			if let Some(h) = below.map(|p| p.split('/').next().unwrap_or("")).filter(|h| !h.is_empty() && !heads.contains(h)) {
				heads.push(h);
			}
		}
		for h in heads {
			let Some(like) = b.face.get("panel") else { break };
			let y = self.m.copy(like, Some(x), &["items_array"]);
			self.m.text(y, "name", h);
			self.m.num(y, "identifier", *next as f64);
			*next += 1;
			let l = self.panel(x, b, t, &if path.is_empty() { h.to_string() } else { format!("{path}/{h}") }, next);
			self.m.point_all(y, "items_array", &l);
			self.m.num(y, "items_num", l.len() as f64);
			out.push(Some(y));
		}
		out
	}
	fn iface(&mut self, y: Ref, t: &NodeTree, i: usize, s: &IfaceSocket, kind: SocketKind) {
		let put = |me: &mut Self, what: &str, v: Got| map::place("@NodeTreeInterfaceSocket", what).is_some_and(|w| me.m.put(y, w, &v));
		self.m.text(y, "name", &s.name);
		self.m.text(y, "description", &s.desc);
		self.m.text(y, "identifier", &socket_name(i));
		self.m.bits(y, "flag", 1, !s.output);
		self.m.bits(y, "flag", 2, s.output);
		put(self, "hide_value", Got::Bool(s.implicit.is_empty() && s.default == Value::None && matches!(kind, SocketKind::Float | SocketKind::Int | SocketKind::Bool | SocketKind::Vector | SocketKind::Color | SocketKind::Rotation)));
		if !s.implicit.is_empty() {
			put(self, "default_input", Got::Word(s.implicit.clone()));
		}
		if s.output && !s.domain.is_empty() {
			put(self, "attribute_domain", Got::Word(s.domain.clone()));
		}
		if !s.attribute.is_empty() {
			self.m.text(y, "default_attribute_name", &s.attribute);
		}
		let Some(p) = self.m.part(y, "socket_data") else { return };
		let menu = if kind == SocketKind::Menu { self.menu_of(t, &s.name, 0) } else { vec![] };
		self.hold_in(p, &s.default, &menu);
		if self.m.has(p, "min") && self.m.has(p, "max") {
			for (f, v) in [("min", s.min), ("max", s.max)] {
				if let Some(v) = v {
					self.m.num(p, f, v);
				}
			}
			let word = match (s.unit.as_str(), kind) {
				("angle", SocketKind::Vector) => "euler",
				("length", SocketKind::Vector) => "translation",
				("length", _) => "distance",
				("time", _) => "time_absolute",
				(w, _) => w,
			};
			if !word.is_empty() && matches!(kind, SocketKind::Float | SocketKind::Vector | SocketKind::Int) {
				put(self, "subtype", Got::Word(word.into()));
			}
		}
	}

	// ---- modifiers
	/// What a modifier gives to the group it runs: once the way of today, and once as custom properties the way older programs read it.
	pub fn arguments(&mut self, x: Ref, m: &Modifier, who: &str) {
		let doc = self.doc;
		let of = m.params.get("group").and_then(Value::as_ref);
		let g = of.and_then(|g| self.give(g));
		self.m.point(x, "node_group", g);
		let Some(t) = of.and_then(|g| doc.node_groups.get(g.id()?)).map(|g| &g.nodes) else { return };
		let group = |me: &mut Self, name: &str| {
			let g = me.m.fresh(x, "IDProperty", 1);
			me.m.text(g, "name", name);
			me.m.num(g, "type", 6);
			g
		};
		let (all, old) = (group(self, "NodesModifierProperties"), group(self, "Nodes Modifier Settings"));
		let sides = [group(self, "inputs"), group(self, "outputs")];
		for (i, s) in t.interface.iter().enumerate() {
			let ident = socket_name(i);
			let entry = group(self, &ident);
			let v = m.params.get(&if s.output { format!("out.{}", s.name) } else { s.name.clone() }).cloned();
			let mut attribute = match &v {
				Some(Value::Map(l)) => l.get("attribute").and_then(Value::as_str).unwrap_or("").to_string(),
				Some(Value::Str(a)) if s.output => a.clone(),
				_ => String::new(),
			};
			if let Some(Value::Map(l)) = &v
				&& s.output && l.get("domain").and_then(Value::as_str).is_some_and(|d| d != s.domain && !(s.domain.is_empty() && d == "point"))
			{
				self.note(format!("{who}: the elements that {} is written to are a setting of the group in the file", s.name));
			}
			if attribute.is_empty() && v.is_none() {
				attribute = s.attribute.clone();
			}
			let text = |me: &mut Self, g: Ref, name: &str, v: &str| {
				if let Some(p) = me.prop(x, name, &v.into()) {
					me.join(g, p);
				}
			};
			let int = |me: &mut Self, g: Ref, name: &str, v: i64| {
				if let Some(p) = me.prop(x, name, &Value::Int(v)) {
					me.join(g, p);
				}
			};
			self.join(sides[s.output as usize], entry);
			if s.output {
				text(self, entry, "attribute_name", &attribute);
				text(self, old, &format!("{ident}_attribute_name"), &attribute);
				continue;
			}
			let kind = SocketKind::from_name(&s.kind).unwrap_or_default();
			let v = v.filter(|v| !matches!(v, Value::Map(_))).unwrap_or_else(|| s.default.clone());
			for (to, name) in [(entry, "value"), (old, ident.as_str())] {
				let p = match kind {
					SocketKind::Float => Some(self.prop_float(x, name, v.f32() as f64)),
					SocketKind::Int => self.prop(x, name, &Value::Int(v.as_i64().unwrap_or(0))),
					SocketKind::Bool => self.prop(x, name, &Value::Bool(v.as_bool().unwrap_or(false))),
					SocketKind::Vector | SocketKind::Rotation => self.prop(x, name, &Value::Vec3(if v == Value::None { Vec3::ZERO } else { v.vec3() })),
					SocketKind::Color => self.prop(x, name, &Value::Vec4(v.vec4())),
					SocketKind::String => self.prop(x, name, &v.as_str().unwrap_or("").into()),
					SocketKind::Menu => {
						let l = self.menu_of(t, &s.name, 0);
						l.iter().find(|w| Some(w.1.as_str()) == v.as_str()).or(l.first()).and_then(|w| self.prop(x, name, &Value::Int(w.0)))
					}
					SocketKind::Object | SocketKind::Collection | SocketKind::Material | SocketKind::Image | SocketKind::Font | SocketKind::Sound => {
						let p = self.m.fresh(x, "IDProperty", 1);
						self.m.text(p, "name", name);
						self.m.num(p, "type", 7);
						let k = v.as_ref().and_then(|k| self.give(k));
						self.m.point(p, "data.pointer", k);
						Some(p)
					}
					_ => None,
				};
				if let Some(p) = p {
					self.join(to, p);
				}
			}
			let field = matches!(kind, SocketKind::Float | SocketKind::Int | SocketKind::Bool | SocketKind::Vector | SocketKind::Color | SocketKind::Rotation);
			int(self, entry, "type", if field { 1 + !attribute.is_empty() as i64 } else if matches!(kind, SocketKind::Geometry | SocketKind::Matrix) { 0 } else { 1 });
			if field {
				text(self, entry, "attribute_name", &attribute);
				int(self, old, &format!("{ident}_use_attribute"), !attribute.is_empty() as i64);
				text(self, old, &format!("{ident}_attribute_name"), &attribute);
			}
		}
		for g in sides {
			self.join(all, g);
		}
		let panels = group(self, "panels");
		self.join(all, panels);
		self.m.point(x, "modifier.system_properties", Some(all));
		self.m.point(x, "settings.properties", Some(old));
	}
}
