//! Motion: the other way round of ../motion.rs. An action has a slot for everything it moves there: a mesh and its shape keys, a
//! material and its nodes are two datablocks.
use super::super::make::Ref;
use super::super::motion::{BONES, NAMES, swap};
use super::super::rna::{self, Got};
use super::super::{kind_here, pick, place_of};
use super::{Out, word};
use r3d_anim::{curve, expr, plan};
use r3d_core::defs::{self, DefKind};
use r3d_core::reflect::split;
use r3d_core::{Action, AreaShape, Curve, CurveSpace, DataKind, DataRef, Driver, Extrapolation, FCurve, FModifier, HandleType, Id, Interp, KeyKind, Keyframe, LightKind, Mesh, NlaKind, NlaStrip, NodeTree, Object, Reflect, Samples, Sound, SplineKind, Value, World};
use rustc_hash::FxHashMap;
use std::f64::consts::{PI, TAU};

/// Where one of our paths leads in the file.
#[derive(Clone)]
struct Goal {
	to: Ref,
	path: String,
	/// place inside of a vector
	index: Option<usize>,
	factor: f64,
}
struct Slot {
	handle: i64,
	name: String,
	/// kind of the datablock, and what it says about it: others about which it says the same have the same slot
	kind: i64,
	says: Vec<(String, usize, u64)>,
	slot: Ref,
	bag: Ref,
}
struct Act {
	r: Ref,
	data: Ref,
	slots: Vec<Slot>,
}
#[derive(Default)]
pub struct Acts(FxHashMap<Id<Action>, Act>);
/// A part of an action: what it moves, the action, number and name of the slot.
type Part = (Ref, Ref, i64, String);

fn quote(s: &str) -> String {
	format!("[\"{}\"]", s.replace('\\', "\\\\").replace('"', "\\\""))
}
fn part(s: &str) -> Option<usize> {
	s.parse().ok().or_else(|| if s.len() == 1 { "xyzw".find(s).or_else(|| "rgba".find(s)) } else { None })
}
fn tree(doc: &r3d_core::Document, of: DataRef) -> Option<&NodeTree> {
	Some(match of.kind {
		DataKind::Material => &doc.materials.get(of.id()?)?.nodes,
		DataKind::World => &doc.worlds.get(of.id()?)?.nodes,
		DataKind::Light => &doc.lights.get(of.id()?)?.nodes,
		DataKind::NodeGroup => &doc.node_groups.get(of.id()?)?.nodes,
		_ => return None,
	})
}
/// Numbers for the words of a key.
fn numbers<T: Reflect + Default>(prop: &str) -> Vec<(T, u8)> {
	let w = rna::table().get("Keyframe").and_then(|t| t.props.get(prop)?[2].as_object());
	w.into_iter().flatten().filter_map(|(k, v)| Some((pick::<T>(k)?, v.as_i64()? as u8))).collect()
}
fn number<T: PartialEq>(l: &[(T, u8)], v: T) -> u8 {
	l.iter().find(|x| x.0 == v).map_or(0, |x| x.1)
}
/// The value on every frame between two.
fn every_frame(c: &FCurve, (a, b): (f64, f64)) -> Vec<Keyframe> {
	let mut l = vec![a];
	let mut t = a.floor() + 1.0;
	while t < b - 1e-6 {
		l.push(t);
		t += 1.0;
	}
	l.push(b);
	l.into_iter().map(|t| Keyframe::with(t, curve::raw(c, t), Interp::Linear)).collect()
}
/// Our expressions are almost Python; functions Python does not have are written out. The name of one for which that is not possible.
fn python(e: &str, vars: &[(String, String)]) -> Result<String, String> {
	let special = |f: &str, a: &[String]| -> Option<String> {
		Some(match (f, a) {
			("sign", [x]) => format!("(({x} > 0) - ({x} < 0))"),
			("fract", [x]) => format!("({x} % 1)"),
			("mix", [a, b, t]) => format!("lerp({a}, {b}, {t})"),
			("step", [e, x]) => format!("(1.0 if {x} >= {e} else 0.0)"),
			("remap", [x, a, b, c, d]) => format!("lerp({c}, {d}, clamp(({x} - {a}) / ({b} - {a})))"),
			("pingpong", [x, l]) => format!("({l} - abs({x} % (2 * {l}) - {l}))"),
			_ => return None,
		})
	};
	let words: Vec<&str> = e.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
	if let Some(w) = words.iter().find(|w| matches!(**w, "noise" | "rand") && !vars.iter().any(|v| v.0 == **w)) {
		return Err(w.to_string());
	}
	let mut out = if words.iter().any(|w| matches!(*w, "sign" | "fract" | "mix" | "step" | "remap" | "pingpong")) {
		expr::Expr::parse(e).map(|x| x.write(&special)).unwrap_or_else(|_| e.to_string())
	} else {
		e.to_string()
	};
	for (n, by) in vars {
		out = swap(&out, n, by);
	}
	Ok(if vars.iter().any(|v| v.0 == "time") { out } else { swap(&out, "time", "(frame / fps)") })
}

impl Out<'_> {
	// ---- from our paths to theirs
	fn goal(&self, of: DataRef, p: &[String]) -> Option<Goal> {
		let to = *self.at.get(&of)?;
		let whole = p.join("/");
		let p: Vec<&str> = p.iter().map(String::as_str).collect();
		let goal = |path: String, index: Option<usize>| Some(Goal { to, path, index, factor: 1.0 });
		// ---- what has a name of its own, first as a whole: shift/0 is shift_x
		let named = |p: &str| NAMES.iter().find(|n| n.0 == of.kind && n.2 == p).map(|n| n.1.to_string());
		let (head, i) = match p.split_last() {
			Some((l, h)) if !h.is_empty() && part(l).is_some() => (h, part(l)),
			_ => (&p[..], None),
		};
		// w x y z there, x y z w here
		let i = if matches!(head.last(), Some(&("rotation_quaternion" | "rotation_axis_angle"))) { i.map(|i| (i + 1) % 4) } else { i };
		let props = |n: &str, l: &[&str]| -> Option<Goal> {
			match l {
				[k] => goal(format!("{n}{}", quote(k)), None),
				[k, i] => goal(format!("{n}{}", quote(k)), Some(part(i)?)),
				_ => None,
			}
		};
		match &p[..] {
			["props", rest @ ..] => return props("", rest),
			["pose", b, "props", rest @ ..] => return props(&format!("pose.bones{}", quote(b)), rest),
			["nodes", n, rest @ ..] => return self.in_tree(of, n, rest),
			_ => {}
		}
		let q = match (of.kind, head) {
			(DataKind::Object, ["pose", b, "constraints", c, rest @ ..]) => {
				let o = self.doc.objects.get(of.id()?)?;
				let kind = &o.pose.get(*b)?.constraints.iter().find(|x| x.name == *c)?.kind;
				let (path, i) = self.limb(&format!("pose.bones{}.constraints{}", quote(b), quote(c)), kind, rest, i)?;
				return goal(path, i);
			}
			(DataKind::Object, ["constraints", c, rest @ ..]) => {
				let kind = &self.doc.objects.get(of.id()?)?.constraints.iter().find(|x| x.name == *c)?.kind;
				let (path, i) = self.limb(&format!("constraints{}", quote(c)), kind, rest, i)?;
				return goal(path, i);
			}
			(DataKind::Object, ["modifiers", m, f @ ("show_viewport" | "show_render")]) => return goal(format!("modifiers{}.{f}", quote(m)), None),
			(DataKind::Object, ["modifiers", m, "params", q]) => {
				let at = format!("modifiers{}", quote(m));
				let m = self.doc.objects.get(of.id()?)?.modifiers.iter().find(|x| x.name == *m)?;
				if m.kind == "nodes" {
					let g = self.doc.node_groups.get(m.params.get("group")?.as_ref()?.id()?)?;
					let k = g.nodes.interface.iter().position(|s| !s.output && s.name == *q)?;
					return goal(format!("{at}.properties.inputs.{}.value", super::nodes::socket_name(k)), i);
				}
				let ty = rna::table().iter().find(|(k, t)| t.dna.ends_with("ModifierData") && kind_here(k) == m.kind)?.1;
				let (k, _, one) = place_of(ty, q)?;
				return goal(format!("{at}.{k}"), one.or(i));
			}
			(DataKind::Object, ["pose", b, f]) => {
				let (f, i) = match BONES.iter().find(|n| n.1 == *f || n.1.split_once('/').is_some_and(|(h, k)| h == *f && part(k) == i)) {
					Some(n) => (n.0, None),
					None => (*f, i),
				};
				rna::table().get("PoseBone")?.props.get(f)?;
				return goal(format!("pose.bones{}.{f}", quote(b)), i);
			}
			(DataKind::Mesh, ["shape_keys", k, f @ ("value" | "mute")]) => {
				let m = self.doc.meshes.get(of.id::<Mesh>()?)?;
				let k = m.shape_keys.iter().find(|s| s.name == *k).or_else(|| m.shape_keys.get(k.parse::<usize>().ok()?))?;
				return Some(Goal { to: *self.keys.get(&of)?, path: format!("key_blocks{}.{f}", quote(&k.name)), index: None, factor: 1.0 });
			}
			(DataKind::Mesh, ["shape_time"]) => return Some(Goal { to: *self.keys.get(&of)?, path: "eval_time".into(), index: None, factor: 1.0 }),
			(DataKind::Armature, ["bones", b, f]) => {
				rna::table().get("Bone")?.props.get(*f)?;
				return goal(format!("bones{}.{f}", quote(b)), i);
			}
			(DataKind::Curve, ["splines", s, "points", k, f]) => {
				let c = self.doc.curves.get(of.id::<Curve>()?)?;
				let bezier = matches!(c.splines.get(s.parse::<usize>().ok()?)?.kind, SplineKind::Bezier | SplineKind::CatmullRom);
				let f = match *f { "left" if bezier => "handle_left", "right" if bezier => "handle_right", f @ ("co" | "tilt" | "radius") => f, _ => return None };
				return goal(format!("splines[{s}].{}[{k}].{f}", if bezier { "bezier_points" } else { "points" }), i);
			}
			(DataKind::World, [f]) if self.sockets.inputs.contains_key(&(of, "Background".into(), "Strength".into())) => {
				let w = self.doc.worlds.get(of.id::<World>()?)?;
				if super::data::has_sky(w) && matches!(*f, "strength" | "color") {
					return None;
				}
				match *f {
					"strength" => return self.input(of, "Background", "Strength", None),
					"color" => return self.input(of, "Background", "Color", i),
					"rotation" => return self.input(of, "Turn", "Rotation", Some(2)).map(|g| Goal { factor: -1.0, ..g }),
					"sun_elevation" | "sun_rotation" => return goal(format!("nodes[\"Sky\"].{f}"), None).map(|g| Goal { to: self.trees[&of], ..g }),
					f => named(f),
				}
			}
			_ => None,
		};
		let mut factor = 1.0;
		if of.kind == DataKind::Light && whole == "power" {
			let l = self.doc.lights.get(of.id()?)?;
			if l.kind == LightKind::Card {
				factor = PI * (l.size_x * l.size_y) as f64 * if l.shape == AreaShape::Disk { PI / 4.0 } else { 1.0 };
			}
		}
		if of.kind == DataKind::Curve && whole == "text/size" {
			let c = self.doc.curves.get(of.id::<Curve>()?)?;
			factor = 1.0 / super::super::data::letters(self.doc.fonts.get(c.text.font)) as f64;
		}
		let joined = head.join("/");
		let (path, i) = match named(&whole) {
			Some(n) => (n, None),
			None => match q.or_else(|| named(&joined)) {
				Some(n) => (n, i),
				None => {
					// the same name in both, as far as it is known there
					let ty = match of.kind {
						DataKind::Object => "Object".to_string(),
						DataKind::Light => format!("Light{}", Self::light_like(self.doc.lights.get(of.id()?)?)),
						DataKind::Camera => "Camera".into(),
						DataKind::Curve => if self.doc.curves.get(of.id::<Curve>()?)?.text.enabled { "TextCurve" } else { "Curve" }.into(),
						DataKind::Material => "Material".into(),
						DataKind::Mesh => "Mesh".into(),
						DataKind::Scene => "Scene".into(),
						DataKind::Sound if matches!(joined.as_str(), "volume" | "pitch") => String::new(),
						_ => return None,
					};
					let [f] = head else { return None };
					if !ty.is_empty() {
						rna::table().get(&ty)?.props.get(*f)?;
					}
					(f.to_string(), i)
				}
			},
		};
		Some(Goal { to, path, index: i, factor })
	}
	/// A setting of a constraint.
	fn limb(&self, at: &str, kind: &str, rest: &[&str], i: Option<usize>) -> Option<(String, Option<usize>)> {
		match rest {
			[f @ ("influence" | "mute")] => Some((format!("{at}.{f}"), None)),
			["params", q] => {
				let t = rna::table().iter().find(|(k, _)| k.ends_with("_CON") && kind_here(k) == kind)?.1;
				let (k, _, one) = place_of(t, q)?;
				Some((format!("{at}.{k}"), one.or(i)))
			}
			_ => None,
		}
	}
	fn input(&self, of: DataRef, node: &str, name: &str, index: Option<usize>) -> Option<Goal> {
		let k = self.sockets.inputs.get(&(of, node.to_string(), name.to_string()))?;
		Some(Goal { to: *self.trees.get(&of)?, path: format!("nodes{}.inputs[{k}].default_value", quote(node)), index, factor: 1.0 })
	}
	fn in_tree(&self, of: DataRef, node: &str, rest: &[&str]) -> Option<Goal> {
		let n = tree(self.doc, of)?.lookup(node)?;
		let node = n.name.as_str();
		let own = |path: String, index: Option<usize>| Some(Goal { to: *self.trees.get(&of)?, path: format!("nodes{}{path}", quote(node)), index, factor: 1.0 });
		let i = |l: &[&str]| match l { [] => Some(None), [i] => part(i).map(Some), _ => None };
		match rest {
			["mute"] => own(".mute".into(), None),
			["inputs", s, rest @ ..] => self.input(of, node, s, i(rest)?),
			["params", "stops", k, c] => {
				let at = format!(".color_ramp.elements[{k}]");
				match part(c)? {
					0 => own(format!("{at}.position"), None),
					c => own(format!("{at}.color"), Some(c - 1)),
				}
			}
			["params", s, rest @ ..] => {
				let i = i(rest)?;
				if let Some(g) = self.input(of, node, s, i) {
					return Some(g);
				}
				if matches!((n.kind.as_str(), *s), ("value", "value") | ("rgb", "color") | ("normal", "direction")) {
					return own(".outputs[0].default_value".into(), i);
				}
				own(format!(".{}", self.sockets.settings.get(&(of, node.to_string(), s.to_string()))?), i)
			}
			_ => None,
		}
	}
	/// Is a property moved by something?
	pub fn moved(&self, of: DataRef, path: &str) -> bool {
		let Some(a) = self.doc.anim(of) else { return false };
		let acts = std::iter::once(a.action).chain(a.nla.iter().flat_map(|t| t.strips.iter().map(|s| s.action)));
		a.drivers.iter().any(|d| d.path == path) || acts.filter_map(|a| self.doc.actions.get(a)).any(|a| a.curve(path).is_some())
	}

	// ---- curves
	fn bezier(&mut self, x: Ref, keys: &[Keyframe], factor: f64) {
		let (interps, eases, hands, kinds) = (numbers::<Interp>("interpolation"), numbers::<r3d_core::Easing>("easing"), numbers::<HandleType>("handle_left_type"), numbers::<KeyKind>("type"));
		let mut b = Vec::with_capacity(keys.len() * 72);
		for (i, k) in keys.iter().enumerate() {
			let y = |v: f64| (v * factor) as f32;
			for v in [(k.frame + k.left_x) as f32, y(k.value + k.left_y), 0.0, k.frame as f32, y(k.value), 0.0, (k.frame + k.right_x) as f32, y(k.value + k.right_y), 0.0, 0.0, 0.0, 0.0] {
				b.extend(v.to_le_bytes());
			}
			b.extend([number(&interps, k.interp), number(&hands, k.left_type), number(&hands, k.right_type), k.selected_left as u8, k.selected as u8, k.selected_right as u8, number(&kinds, k.kind), number(&eases, k.easing)]);
			// nothing said is as far as the values are apart here, and no swing at all there
			let swing = match keys.get(i + 1) {
				Some(n) if k.interp == Interp::Elastic && k.amplitude == 0.0 => y((n.value - k.value).abs()),
				_ if k.amplitude <= 1e-6 => 0.0,
				_ => y(k.amplitude as f64),
			};
			for v in [k.back, swing, k.period] {
				b.extend(v.to_le_bytes());
			}
			b.extend([0; 4]);
		}
		let l = self.m.fresh(x, "BezTriple", keys.len());
		self.m.fill(l, &b);
		self.m.point(x, "bezt", Some(l));
		self.m.num(x, "totvert", keys.len() as f64);
	}
	/// `turn`: the action repeats itself between these frames.
	fn line(&mut self, of: Ref, c: &FCurve, path: &str, index: usize, factor: f64, turn: Option<(f64, f64)>) -> Ref {
		let x = self.m.fresh(of, "FCurve", 1);
		self.m.text(x, "rna_path", path);
		self.m.num(x, "array_index", index as f64);
		for f in ["auto_smoothing", "color_mode"] {
			self.m.num(x, f, 1);
		}
		self.switch(x, "FCurve", &[("hide", c.hidden), ("select", c.selected), ("lock", c.locked), ("mute", c.mute)]);
		self.choose(x, "FCurve", "extrapolation", &word(&c.extrapolation));
		// ---- keys; what no kind of key can say is there frame by frame
		let ends = curve::range(c).filter(|e| e.1 > e.0);
		let short = turn.is_some_and(|t| ends.is_some_and(|e| (e.0 - t.0).abs().max((e.1 - t.1).abs()) > 1e-6));
		let log = c.space == CurveSpace::Log && c.keys.iter().any(|k| !matches!(k.interp, Interp::Constant | Interp::Bezier));
		if let Some(e) = turn.filter(|_| short).or(ends.filter(|_| log && c.samples.is_none())) {
			self.bezier(x, &every_frame(c, e), factor);
		} else if let Some(Samples { grid, values }) = &c.samples {
			let n = grid.len().min(values.len());
			if n > 0 && grid[..n].iter().enumerate().all(|(i, t)| *t == grid[0].round() + i as f64) {
				let l = self.m.fresh(x, "FPoint", n);
				let b: Vec<u8> = grid.iter().zip(values.iter()).flat_map(|(t, v)| [(*t as f32).to_le_bytes(), ((v * factor) as f32).to_le_bytes(), [0; 4], [0; 4]].concat()).collect();
				self.m.fill(l, &b);
				self.m.point(x, "fpt", Some(l));
				self.m.num(x, "totvert", n as f64);
			} else {
				let l: Vec<Keyframe> = grid.iter().zip(values.iter()).map(|(t, v)| Keyframe::with(*t, *v, Interp::Linear)).collect();
				self.bezier(x, &l, factor);
			}
		} else {
			let mut l = c.keys.to_vec();
			// a cubic with its slopes at the keys has its handles at a third of the way
			for i in 1..l.len() {
				if l[i - 1].interp == Interp::Monotone {
					let h = (l[i].frame - l[i - 1].frame) / 3.0;
					let (a, b) = (curve::monotone_slope(c, i - 1), curve::monotone_slope(c, i));
					(l[i - 1].right_x, l[i - 1].right_y, l[i - 1].right_type) = (h, h * a, HandleType::Free);
					(l[i].left_x, l[i].left_y, l[i].left_type) = (-h, -h * b, HandleType::Free);
				}
			}
			l.iter_mut().filter(|k| k.interp == Interp::Monotone).for_each(|k| k.interp = Interp::Bezier);
			self.bezier(x, &l, factor);
		}
		if turn.is_some() && (short || ends.is_some()) {
			self.curve_modifier(x, &FModifier { name: "Cycles".into(), ..Default::default() }, factor);
		}
		for m in &c.modifiers {
			self.curve_modifier(x, m, factor);
		}
		x
	}
	fn curve_modifier(&mut self, x: Ref, m: &FModifier, factor: f64) {
		let (ty, dna) = match m.kind.as_str() {
			"cycles" => ("FM_CYCLES", "FMod_Cycles"),
			"noise" => ("FM_NOISE", "FMod_Noise"),
			"generator" => ("FM_GENERATOR", "FMod_Generator"),
			"function" | "sine" => ("FM_FNGENERATOR", "FMod_FunctionGenerator"),
			"envelope" => ("FM_ENVELOPE", "FMod_Envelope"),
			"limits" => ("FM_LIMITS", "FMod_Limits"),
			"stepped" => ("FM_STEPPED", "FMod_Stepped"),
			k => return self.note(format!("the curve modifier {k} does not exist in the file")),
		};
		let action = self.m.base.ids("AC").next().unwrap();
		let Some(like) = action.list("curves").first().and_then(|c| c.list("modifiers").into_iter().find(|m| m.ptr("data").is_some_and(|d| d.name() == dna))) else { return };
		let y = self.m.copy(&like, Some(x), &["curve"]);
		self.m.push(x, "modifiers", y);
		self.m.text(y, "name", &m.name);
		self.m.num(y, "flag", 0);
		let def = defs::def(DefKind::FModifier, &m.kind);
		let get = |k: &str| def.as_ref().map_or(Value::None, |d| d.get(&m.params, k));
		let num = |k: &str| get(k).as_f64().unwrap_or(0.0);
		let yes = |k: &str| get(k).as_bool().unwrap_or(false);
		self.switch(y, ty, &[("mute", m.mute), ("use_restricted_range", yes("use_range")), ("use_influence", m.influence != 1.0)]);
		for (f, v) in [("influence", m.influence as f64), ("sfra", num("start")), ("efra", num("end")), ("blendin", num("blend_in")), ("blendout", num("blend_out"))] {
			self.m.num(y, f, v);
		}
		let set = |me: &mut Self, l: &[(&str, f64)]| {
			for (p, v) in l {
				me.set(y, ty, p, Got::Num(*v));
			}
		};
		match m.kind.as_str() {
			"cycles" => {
				for (a, b) in [("before", "mode_before"), ("after", "mode_after")] {
					self.choose(y, ty, b, get(a).as_str().unwrap_or("repeat"));
				}
				set(self, &[("cycles_before", num("cycles_before")), ("cycles_after", num("cycles_after"))]);
			}
			"noise" => {
				let blend = get("blend");
				self.choose(y, ty, "blend_type", blend.as_str().unwrap_or("add"));
				let f = if blend.as_str() == Some("multiply") { 1.0 } else { factor };
				set(self, &[("strength", num("strength") * f), ("scale", num("scale")), ("offset", num("offset")), ("phase", num("phase")), ("lacunarity", num("lacunarity")), ("roughness", num("roughness")), ("depth", num("depth"))]);
				self.note("the noise of curves has other bumps in the file, with the same size and strength");
			}
			"generator" => {
				let mut l: Vec<f64> = match get("coefficients") { Value::List(l) => l.iter().filter_map(Value::as_f64).collect(), _ => vec![] };
				if l.is_empty() {
					l = ["c0", "c1", "c2", "c3"].map(num).to_vec();
				}
				while l.len() > 2 && l.last() == Some(&0.0) {
					l.pop();
				}
				l.resize(l.len().max(2), 0.0);
				self.m.raw(y, "data>coefficients", l.iter().flat_map(|v| ((v * factor) as f32).to_le_bytes()).collect());
				self.m.num(y, "data>arraysize", l.len() as f64);
				self.m.num(y, "data>poly_order", l.len() as f64 - 1.0);
				self.m.num(y, "data>mode", 0);
				self.switch(y, ty, &[("use_additive", yes("additive"))]);
			}
			"function" => {
				self.choose(y, ty, "function_type", get("function").as_str().unwrap_or("sin"));
				set(self, &[("amplitude", num("amplitude") * factor), ("value_offset", num("value_offset") * factor), ("phase_multiplier", num("phase_multiplier")), ("phase_offset", num("phase_offset"))]);
				self.switch(y, ty, &[("use_additive", yes("additive"))]);
			}
			"sine" => {
				self.choose(y, ty, "function_type", "sin");
				set(self, &[("amplitude", num("amplitude") * factor), ("value_offset", 0.0), ("phase_multiplier", TAU / num("period").max(1e-6)), ("phase_offset", num("phase"))]);
				self.switch(y, ty, &[("use_additive", true)]);
			}
			"envelope" => {
				set(self, &[("reference_value", num("reference") * factor), ("default_min", num("min") * factor), ("default_max", num("max") * factor)]);
				let l: Vec<[f64; 3]> = match get("points") {
					Value::List(l) => l.iter().filter_map(|p| match p {
						Value::Vec3(p) => Some(p.to_array().map(|v| v as f64)),
						Value::List(p) => Some([0, 1, 2].map(|i| p.get(i).and_then(Value::as_f64).unwrap_or(0.0))),
						_ => None,
					}).collect(),
					_ => vec![],
				};
				if let Some(d) = self.m.fresh_at(y, "data>data", l.len()) {
					for (i, [t, lo, hi]) in l.iter().enumerate() {
						let d = self.m.nth(d, i);
						for (f, v) in [("time", *t), ("min", lo * factor), ("max", hi * factor)] {
							self.m.num(d, f, v);
						}
					}
				}
				self.m.num(y, "data>totvert", l.len() as f64);
			}
			"limits" => {
				for (ours, on, theirs, f) in [("min", "use_min_y", "min_y", factor), ("max", "use_max_y", "max_y", factor), ("min_frame", "use_min_x", "min_x", 1.0), ("max_frame", "use_max_x", "max_x", 1.0)] {
					// older ones have the number only
					let used = m.params.contains_key(ours) && m.params.get(&format!("use_{ours}")).and_then(Value::as_bool).unwrap_or(true);
					self.switch(y, ty, &[(on, used)]);
					set(self, &[(theirs, num(ours) * f)]);
				}
			}
			_ => set(self, &[("frame_step", num("step")), ("frame_offset", num("offset"))]),
		}
	}

	// ---- actions
	/// The action in the file, with a slot for everything in it that has a place there.
	fn play(&mut self, id: Id<Action>, of: DataRef) -> Vec<Part> {
		let doc = self.doc;
		let Some(a) = doc.actions.get(id) else { return vec![] };
		let mut sides: Vec<(Ref, Vec<(&FCurve, Goal)>)> = Vec::new();
		let mut lost: Vec<&str> = Vec::new();
		for c in &a.curves {
			match self.goal(of, &split(&c.path)) {
				Some(g) => match sides.iter_mut().find(|s| s.0 == g.to) {
					Some(s) => s.1.push((c, g)),
					None => sides.push((g.to, vec![(c, g)])),
				},
				None => lost.push(&c.path),
			}
		}
		if let Some(p) = lost.first() {
			let more = if lost.len() > 1 { format!(" and {} more", lost.len() - 1) } else { String::new() };
			self.note(format!("{}: the action {} moves {p}{more}, which has no place in the file", doc.path_of(of), a.name));
		}
		if sides.is_empty() {
			return vec![];
		}
		if !self.acts.0.contains_key(&id) {
			let r = self.copy("AC", "Action", &a.name, &["slot_array", "strip_keyframe_data_array", "curves", "groups", "markers"]);
			let data = self.m.fresh(r, "ActionStripKeyframeData", 1);
			self.m.point_all(r, "strip_keyframe_data_array", &[Some(data)]);
			self.m.num(r, "strip_keyframe_data_array_num", 1);
			self.m.num(r, "slot_array_num", 0);
			self.switch(r, "Action", &[("use_cyclic", a.cyclic), ("use_frame_range", a.use_range)]);
			self.m.num(r, "frame_start", a.frame_start);
			self.m.num(r, "frame_end", a.frame_end);
			self.props(r, "id.properties", &a.props);
			self.acts.0.insert(id, Act { r, data, slots: vec![] });
		}
		// to repeat is a mark there and no more; what repeats is the curve
		let turn = a.range().filter(|r| a.cyclic && r.1 > r.0);
		let mut out = Vec::new();
		for (to, mut l) in sides {
			let name = self.m.text_of(to, "id.name");
			let code = name.as_bytes();
			let kind = code[0] as i64 | (code[1] as i64) << 8;
			// members of a group stand together
			let mut groups: Vec<&str> = Vec::new();
			l.iter().for_each(|(c, _)| if !c.group.is_empty() && !groups.contains(&c.group.as_str()) { groups.push(&c.group) });
			l.sort_by_key(|(c, _)| groups.iter().position(|g| *g == c.group).unwrap_or(groups.len()));
			let says: Vec<(String, usize, u64)> = l.iter().map(|(_, g)| (g.path.clone(), g.index.unwrap_or(0), g.factor.to_bits())).collect();
			let act = &self.acts.0[&id];
			let (r, data) = (act.r, act.data);
			if let Some(s) = act.slots.iter().find(|s| s.kind == kind && s.says == says) {
				out.push((to, r, s.handle, s.name.clone()));
				continue;
			}
			let handle = act.slots.len() as i64 + 1;
			let name = (0..).map(|i| if i == 0 { name.clone() } else { format!("{name}.{i:03}") }).find(|n| act.slots.iter().all(|s| s.name != *n)).unwrap();
			let slot = self.m.fresh(r, "ActionSlot", 1);
			self.m.text(slot, "name", &name);
			for (f, v) in [("idtype", kind), ("handle", handle), ("slot_flags", 1)] {
				self.m.num(slot, f, v as f64);
			}
			let bag = self.m.fresh(r, "ActionChannelBag", 1);
			self.m.num(bag, "slot_handle", handle as f64);
			let curves: Vec<Ref> = l.iter().map(|(c, g)| self.line(r, c, &g.path, g.index.unwrap_or(0), g.factor, turn)).collect();
			let mut all = Vec::new();
			for g in &groups {
				let x = self.m.fresh(r, "bActionGroup", 1);
				let mine: Vec<usize> = (0..l.len()).filter(|i| l[*i].0.group == **g).collect();
				self.m.text(x, "name", g);
				for (f, v) in [("fcurve_range_start", mine[0] as f64), ("fcurve_range_length", mine.len() as f64), ("flag", 1.0)] {
					self.m.num(x, f, v);
				}
				self.m.point(x, "channel_bag", Some(bag));
				for i in mine {
					self.m.point(curves[i], "grp", Some(x));
				}
				all.push(Some(x));
			}
			self.m.point_all(bag, "group_array", &all);
			self.m.num(bag, "group_array_num", all.len() as f64);
			self.m.point_all(bag, "fcurve_array", &curves.iter().copied().map(Some).collect::<Vec<_>>());
			self.m.num(bag, "fcurve_array_num", curves.len() as f64);
			let slots = &mut self.acts.0.get_mut(&id).unwrap().slots;
			slots.push(Slot { handle, name: name.clone(), kind, says, slot, bag });
			let (s, b): (Vec<_>, Vec<_>) = slots.iter().map(|s| (Some(s.slot), Some(s.bag))).unzip();
			self.m.point_all(r, "slot_array", &s);
			self.m.point_all(data, "channelbag_array", &b);
			for (x, f, v) in [(r, "slot_array_num", s.len() as f64), (data, "channelbag_array_num", b.len() as f64), (r, "last_slot_handle", handle as f64)] {
				self.m.num(x, f, v);
			}
			if handle == 1 {
				self.m.num(r, "idroot", kind as f64);
			}
			out.push((to, r, handle, name));
		}
		out
	}
	/// What moves a datablock.
	fn moving(&mut self, to: Ref) -> Ref {
		self.m.part(to, "adt").unwrap_or_else(|| {
			let x = self.m.fresh(to, "AnimData", 1);
			self.m.num(x, "act_influence", 1);
			self.m.point(to, "adt", Some(x));
			x
		})
	}
	fn strip(&mut self, s: &NlaStrip, of: DataRef, to: Ref) -> Option<Ref> {
		let act = if s.kind == NlaKind::Clip { Some(self.play(s.action, of).into_iter().find(|p| p.0 == to)?) } else { None };
		let mut kids: Vec<&NlaStrip> = s.strips.iter().collect();
		kids.sort_by(|a, b| a.start.total_cmp(&b.start));
		let kids: Vec<Ref> = kids.into_iter().filter_map(|k| self.strip(k, of, to)).collect();
		if s.kind == NlaKind::Meta && kids.is_empty() {
			return None;
		}
		let x = self.m.fresh(to, "NlaStrip", 1);
		self.m.text(x, "name", &s.name);
		self.m.num(x, "type", match s.kind { NlaKind::Clip => 0, NlaKind::Transition => 1, NlaKind::Meta => 2 });
		if let Some((_, a, handle, name)) = act {
			self.m.point(x, "act", Some(a));
			self.m.num(x, "action_slot_handle", handle as f64);
			self.m.text(x, "action_slot_name", &name);
		}
		self.m.relist(x, "strips", &kids);
		for (f, v) in [("start", s.start), ("end", s.end), ("actstart", s.action_start), ("actend", s.action_end), ("repeat", s.repeat), ("scale", s.scale), ("influence", s.influence as f64), ("blendin", s.blend_in), ("blendout", s.blend_out)] {
			self.m.num(x, f, v);
		}
		self.choose(x, "NlaStrip", "blend_type", &word(&s.blend));
		self.choose(x, "NlaStrip", "extrapolation", &word(&s.extend));
		self.switch(x, "NlaStrip", &[("use_reverse", s.reversed), ("mute", s.mute), ("select", s.selected)]);
		for c in &s.curves {
			let (path, on) = match c.path.as_str() { "influence" => ("influence", "use_animated_influence"), "time" => ("strip_time", "use_animated_time"), _ => continue };
			let y = self.line(x, c, path, 0, 1.0, None);
			self.m.push(x, "fcurves", y);
			self.switch(x, "NlaStrip", &[(on, true)]);
		}
		Some(x)
	}
	/// Another track at the top; it is not a part of a library.
	fn track(&mut self, to: Ref, name: &str, strips: &[Ref]) -> Ref {
		let adt = self.moving(to);
		let x = self.m.fresh(to, "NlaTrack", 1);
		self.m.text(x, "name", name);
		self.m.num(x, "flag", 1 << 16);
		self.m.num(x, "index", self.m.list(adt, "nla_tracks").len() as f64);
		self.m.relist(x, "strips", strips);
		self.m.push(adt, "nla_tracks", x);
		x
	}
	/// Everything that moves a datablock.
	pub fn anim(&mut self, of: DataRef) {
		curve::register_defs();
		self.sounds(of);
		let Some(a) = self.doc.anim(of).filter(|a| !a.is_empty()) else { return };
		// ---- while a strip is edited its action stands in for the real one
		let action = a.tweak.as_ref().map_or(a.action, |t| t.stash);
		for (to, act, handle, name) in self.play(action, of) {
			let x = self.moving(to);
			self.m.point(x, "action", Some(act));
			self.m.num(x, "slot_handle", handle as f64);
			self.m.text(x, "slot_name", &name);
		}
		// ---- tracks: every datablock that is moved there has its own
		fn used(l: &[NlaStrip], out: &mut Vec<Id<Action>>) {
			for s in l {
				if s.kind == NlaKind::Clip {
					out.push(s.action);
				}
				used(&s.strips, out);
			}
		}
		let mut l = Vec::new();
		a.nla.iter().for_each(|t| used(&t.strips, &mut l));
		let mut to: Vec<Ref> = Vec::new();
		for a in l {
			for p in self.play(a, of) {
				if !to.contains(&p.0) {
					to.push(p.0);
				}
			}
		}
		for to in to {
			for t in &a.nla {
				let mut l: Vec<&NlaStrip> = t.strips.iter().collect();
				l.sort_by(|a, b| a.start.total_cmp(&b.start));
				let l: Vec<Ref> = l.into_iter().filter_map(|s| self.strip(s, of, to)).collect();
				if l.is_empty() {
					continue;
				}
				let x = self.track(to, &t.name, &l);
				self.switch(x, "NlaTrack", &[("mute", t.mute), ("is_solo", t.solo), ("lock", t.locked)]);
				if t.solo {
					let adt = self.moving(to);
					self.m.bits(adt, "flag", 1, true);
				}
			}
		}
		for d in &a.drivers {
			if let Err(e) = self.driver(d, of) {
				self.note(format!("{}: the driver of {} is left out: {e}", self.doc.path_of(of), d.path));
			}
		}
	}
	/// When a speaker plays: a track with sounds.
	fn sounds(&mut self, of: DataRef) {
		let doc = self.doc;
		let Some(s) = of.id::<Object>().and_then(|o| doc.objects.get(o)?.data?.id::<Sound>()).and_then(|s| doc.sounds.get(s)).filter(|s| !s.starts.is_empty()) else { return };
		let to = self.at[&of];
		let frames = s.samples.len() as f64 / (s.channels.max(1) as f64 * s.sample_rate.max(1) as f64) * doc.active_scene().fps;
		let l: Vec<Ref> = s.starts.iter().map(|t| {
			let x = self.m.fresh(to, "NlaStrip", 1);
			self.m.text(x, "name", "NlaStrip");
			for (f, v) in [("type", 3.0), ("start", *t as f64), ("end", *t as f64 + if frames >= 1.0 { frames } else { 100.0 }), ("repeat", 1.0), ("scale", 1.0), ("influence", 1.0)] {
				self.m.num(x, f, v);
			}
			self.choose(x, "NlaStrip", "extrapolation", "nothing");
			x
		}).collect();
		self.track(to, "SoundTrack", &l);
	}

	// ---- drivers
	/// The object, or its bone, a variable looks at.
	fn seen(&mut self, v: Ref, k: usize, of: DataRef, path: &str) -> Result<Id<Object>, String> {
		let (id, bone) = plan::who(self.doc, &plan::own_path(self.doc, of, path)).ok_or_else(|| format!("there is no {path}"))?;
		let o = self.give_id(id);
		let t = self.m.nth_at(v, "targets", k);
		self.m.point(t, "id", o);
		self.m.text(t, "pchan_name", bone.as_deref().unwrap_or(""));
		self.m.num(t, "idtype", (b'O' as i64 | (b'B' as i64) << 8) as f64);
		self.m.num(t, "flag", 3);
		Ok(id)
	}
	fn driver(&mut self, d: &Driver, of: DataRef) -> Result<(), String> {
		let g = self.goal(of, &split(&d.path)).ok_or("it has no place in the file")?;
		let rig = self.m.base.ids("OB").find(|a| a.id() == "Rig").unwrap();
		let like = rig.ptr("adt").unwrap().list("drivers")[0];
		let adt = self.moving(g.to);
		let x = self.m.copy(&like, Some(g.to), &["rna_path"]);
		self.m.text(x, "rna_path", &g.path);
		self.m.num(x, "array_index", g.index.unwrap_or(0) as f64);
		self.m.num(x, "active_keyframe_index", 0);
		self.switch(x, "FCurve", &[("select", false), ("mute", d.mute)]);
		self.choose(x, "FCurve", "extrapolation", &word(&Extrapolation::Linear));
		self.m.clear(x, "driver>variables");
		let mut swaps = Vec::new();
		for v in &d.vars {
			let y = self.m.fresh(x, "DriverVar", 1);
			self.m.text(y, "name", &v.name);
			let kind = match v.kind.as_str() {
				"distance" | "rotation_difference" => {
					self.seen(y, 0, of, &v.path)?;
					self.seen(y, 1, of, &v.other)?;
					self.m.num(y, "num_targets", 2);
					if v.kind == "distance" { "loc_diff" } else { "rotation_diff" }
				}
				"transform" => {
					let id = self.seen(y, 0, of, &v.path)?;
					self.m.num(y, "num_targets", 1);
					let bone = !self.m.text_of(y, "targets[0].pchan_name").is_empty();
					let free = !bone && self.doc.objects.get(id).is_some_and(|o| o.parent == Id::NONE);
					let c = if v.channel.is_empty() { "loc_x" } else { &v.channel };
					let (c, turn) = match c.split_once('_') {
						Some(("swing", a)) => ("rot_w".to_string(), format!("swing_twist_{a}")),
						Some(("twist", a)) => (format!("rot_{a}"), format!("swing_twist_{a}")),
						Some(("rot", "w")) => (c.into(), "quaternion".into()),
						_ => (c.to_string(), "xyz".into()),
					};
					self.choose(y, "DriverTarget", "transform_type", &c);
					self.choose(y, "DriverTarget", "rotation_mode", &turn);
					// the local space of an object without a parent has the object's own axes there
					self.choose(y, "DriverTarget", "transform_space", match v.space.as_str() { "transform" => "transform_space", "local" if !free => "local_space", "own_axes" => "local_space", _ => "world_space" });
					"transforms"
				}
				_ => {
					let (r, p) = self.doc.resolve(&plan::own_path(self.doc, of, &v.path)).map_err(|e| format!("{}: {e}", v.name))?;
					self.give(r);
					self.fill();
					let g = self.goal(r, &p).ok_or_else(|| format!("{} reads {}, which has no place in the file", v.name, v.path))?;
					let t = self.m.nth_at(y, "targets", 0);
					self.m.point(t, "id", Some(g.to));
					self.m.text(t, "rna_path", &match g.index { Some(i) => format!("{}[{i}]", g.path), None => g.path.clone() });
					let name = self.m.text_of(g.to, "id.name");
					let code = name.as_bytes();
					self.m.num(t, "idtype", (code[0] as i64 | (code[1] as i64) << 8) as f64);
					self.m.num(y, "num_targets", 1);
					if g.factor != 1.0 {
						swaps.push((v.name.clone(), format!("({} / {})", v.name, g.factor)));
					}
					"single_prop"
				}
			};
			self.choose(y, "DriverVariable", "type", kind);
			self.m.push(x, "driver>variables", y);
		}
		// ---- what it says
		let e = if d.expression.trim().is_empty() { d.vars.first().map_or("0.0", |v| &v.name) } else { &d.expression };
		if d.vars.iter().any(|v| v.name == "time") {
			swaps.push(("time".into(), "time".into()));
		}
		let mut e = python(e, &swaps).map_err(|f| format!("{f}() does not exist in the file"))?;
		if g.factor != 1.0 {
			e = format!("({e}) * {}", g.factor);
		}
		if e.len() > 255 {
			return Err("the expression is too long".into());
		}
		self.m.text(x, "driver>expression", &e);
		self.choose_in(x, "driver", "Driver", "type", "scripted");
		self.m.push(adt, "drivers", x);
		Ok(())
	}
	fn choose_in(&mut self, r: Ref, at: &str, ty: &str, prop: &str, word: &str) {
		if let Some(r) = self.m.part(r, at) {
			self.choose(r, ty, prop, word);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn expressions_of_python() {
		let p = |e: &str| python(e, &[]).unwrap();
		assert_eq!(p("sin(a * 2) if b else time"), "sin(a * 2) if b else (frame / fps)");
		assert_eq!(p("mix(a, b + 1, 0.5) * 2"), "lerp(a, (b + 1), 0.5) * 2");
		assert_eq!(p("fract(a - b)**-c"), "((a - b) % 1) ** -c");
		assert_eq!(p("step(1, x) + (not y)"), "(1.0 if x >= 1 else 0.0) + (not y)");
		assert_eq!(python("a + ab", &[("a".into(), "(a / 2)".into())]).unwrap(), "(a / 2) + ab");
		assert_eq!(python("noise(a)", &[]).unwrap_err(), "noise");
		assert_eq!(quote("A \"b\" \\"), r#"["A \"b\" \\"]"#);
	}
}
