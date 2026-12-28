//! Lattices, hair, points, metaballs, surfaces and drawings of a .blend file, against what the reference makes of them.
//! The file comes from tools/blend_shapes_test.py.
use glam::{Vec3, Vec4};
use r3d_core::*;
use r3d_eval::{Evaluator, Options, World};
use r3d_geom::Geometry;
use serde_json::{Value, json};
use std::sync::Arc;

fn data(name: &str) -> String {
	format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))
}
/// `again`: what is left of the file after it was written and read once more.
fn open(again: bool) -> (Session, Vec<String>, Value) {
	let want = serde_json::from_str(&std::fs::read_to_string(data("shapes.json")).unwrap()).unwrap();
	let (mut s, notes) = read(&data("shapes.blend"));
	if !again {
		return (s, notes, want);
	}
	static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
	let p = std::env::temp_dir().join(format!("r3d-shapes-{}-{}.blend", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
	s.run("file.export", json!({ "path": p })).unwrap();
	let (s, more) = read(&p.to_string_lossy());
	if std::env::var("R3D_KEEP").is_err() {
		std::fs::remove_file(&p).unwrap();
	}
	(s, more, want)
}
fn read(path: &str) -> (Session, Vec<String>) {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_rig::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_io::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	let all: Vec<_> = s.doc.objects.ids();
	all.into_iter().for_each(|o| s.doc.objects.remove(o).map(|_| ()).unwrap_or(()));
	let v = s.run("file.import", json!({ "path": path })).unwrap();
	let notes = v["notes"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect();
	(s, notes)
}
fn vec3(v: &Value) -> Vec3 {
	let f = |i: usize| v[i].as_f64().unwrap() as f32;
	Vec3::new(f(0), f(1), f(2))
}
fn object<'a>(s: &'a Session, n: &str) -> &'a Object {
	s.doc.objects.get(s.doc.objects.find(n).unwrap_or_else(|| panic!("no object {n}"))).unwrap()
}
/// What an object shows, in its own space.
fn shown(s: &Session, n: &str) -> Arc<Geometry> {
	let ev = Evaluator::new();
	let (doc, o) = (ev.at(&s.doc, 1.0), Options { time: 1.0, render: false, aspect: 1.0, camera: Id::NONE });
	let world = World::new(&doc);
	ev.geometry(&doc, &world, doc.objects.find(n).unwrap(), &o).unwrap_or_else(|| panic!("{n} shows nothing"))
}
fn volume(m: &Mesh) -> f64 {
	let t: Vec<[u32; 3]> = m.tris().0.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect();
	r3d_geom::relax::volume(&m.positions, &t)
}
fn mesh(s: &Session, n: &str) -> Mesh {
	shown(s, n).mesh.clone().unwrap_or_else(|| panic!("{n} has no mesh"))
}

#[test]
fn lattices_bend_as_in_the_reference() {
	lattices(false);
	lattices(true);
}
fn lattices(again: bool) {
	let (s, _, want) = open(again);
	for k in ["LINEAR", "CARDINAL", "CATMULL_ROM", "BSPLINE"] {
		let n = format!("Box KEY_{k}");
		let m = mesh(&s, &n);
		let far = m.positions.iter().zip(want[&n].as_array().unwrap()).map(|(a, b)| a.distance(vec3(b))).fold(0.0f32, f32::max);
		assert_eq!(m.positions.len(), 27);
		assert!(far < 2e-5, "{n}: {far}");
	}
}
#[test]
fn hair_and_points() {
	hair(false);
	hair(true);
}
fn hair(again: bool) {
	let (s, notes, want) = open(again);
	let h = object(&s, "Fur").data_id::<Hair>().unwrap_or_else(|| panic!("{notes:?}"));
	let h = s.doc.hairs.get(h).unwrap();
	assert_eq!(h.offsets[..], [0, 4, 7, 12]);
	for ((p, r), w) in h.points.iter().zip(h.radii.iter()).zip(want["hair"].as_array().unwrap()) {
		assert!(p.distance(vec3(&w[0])) < 1e-6 && (r - w[1].as_f64().unwrap() as f32).abs() < 1e-7);
	}
	assert_eq!(h.roots[2].to_array(), [0.5, 0.6]);
	assert_eq!((h.surface, h.materials.len()), (s.doc.objects.find("Ground").unwrap(), 1));
	let m = object(&s, "Dust").data_id::<Mesh>().unwrap_or_else(|| panic!("{notes:?}"));
	let m = s.doc.meshes.get(m).unwrap();
	assert_eq!((m.positions.len(), m.faces()), (6, 0));
	assert!(m.positions[3].distance(Vec3::new(3.0, 0.9, 0.0)) < 1e-6);
	assert!((m.floats("radius").unwrap()[5] - 0.1).abs() < 1e-6);
	if again {
		return;
	}
	assert_eq!(shown(&s, "Dust").points.as_ref().unwrap().verts(), 6);
}
#[test]
fn metaballs_and_surfaces() {
	surfaces(false);
	surfaces(true);
}
fn surfaces(again: bool) {
	let (s, notes, want) = open(again);
	for (n, share) in [("Blob", 0.01), ("Solo", 0.004), ("Wave", 1e-4), ("Ring", 1e-4)] {
		let (m, w) = (mesh(&s, n), &want[n]);
		let volume = volume(&m);
		let v = w["volume"].as_f64().unwrap();
		// written it is a mesh, as fine as for the final picture
		assert!((volume - v).abs() < v * share * if again { 2.0 } else { 1.0 }, "{n}: volume {volume} instead of {v}\n{notes:?}");
		let (low, high) = m.positions.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |b, p| (b.0.min(*p), b.1.max(*p)));
		let far = low.distance(vec3(&w["low"])).max(high.distance(vec3(&w["high"])));
		assert!(far < if share < 1e-3 { 1e-5 } else { 0.04 }, "{n}: {low} {high} instead of {} {}", w["low"], w["high"]);
		if share < 1e-3 {
			assert_eq!((m.positions.len(), m.faces()), (w["count"].as_u64().unwrap() as usize, w["faces"].as_u64().unwrap() as usize), "{n}");
			// the same points, whatever their order
			for p in w["points"].as_array().unwrap() {
				let p = vec3(p);
				let d = m.positions.iter().map(|q| q.distance(p)).fold(f32::INFINITY, f32::min);
				assert!(d < 1e-5, "{n}: nothing at {p}, {d} away");
			}
		}
	}
	assert!(object(&s, "Blob.001").modifiers.is_empty());
}
#[test]
fn drawings() {
	drawing(false);
	drawing(true);
}
fn drawing(again: bool) {
	let (s, notes, _) = open(again);
	let d = object(&s, "Sketch").data_id::<Drawing>().unwrap_or_else(|| panic!("{notes:?}"));
	let d = s.doc.drawings.get(d).unwrap();
	let names: Vec<_> = d.layers.iter().map(|l| (l.name.as_str(), l.group, l.parent.as_str())).collect();
	assert_eq!(names, [("Lines", false, ""), ("Folder", true, ""), ("Areas", false, "Folder")]);
	let (l, a) = (&d.layers[0], &d.layers[2]);
	assert!((l.opacity - 0.8).abs() < 1e-6 && l.tint == Vec3::new(1.0, 0.5, 0.0) && (l.tint_factor - 0.25).abs() < 1e-6, "{} {} {}", l.opacity, l.tint, l.tint_factor);
	assert_eq!((l.location, l.scale), (Vec3::Z, Vec3::new(1.0, 1.0, 2.0)));
	assert!((l.rotation.y - 0.3).abs() < 1e-6);
	assert_eq!(l.frames.iter().map(|f| (f.frame, f.strokes.len())).collect::<Vec<_>>(), [(1, 2), (10, 2)]);
	let x = &l.frames[1].strokes[0];
	assert!(x.points[1].distance(Vec3::new(0.5, 0.0, 2.0 * 1f32.sin())) < 1e-6 && x.handles.is_empty());
	assert!((x.width - 0.1).abs() < 1e-6 && (x.pressure[0] - 0.4).abs() < 1e-5 && (x.opacity[2] - 0.8).abs() < 1e-6, "{} {:?}", x.width, x.pressure);
	assert_eq!((x.colors[1].to_array(), x.colors[0].w), ([0.0, 1.0, 0.0, 0.5], 0.0));
	assert!(x.stroke && !x.fill && !x.cyclic && l.frames[1].strokes[1].cyclic);
	assert!((x.stroke_color - glam::Vec4::new(0.8, 0.1, 0.2, 0.9)).abs().max_element() < 1e-6);
	assert_eq!((a.blend, a.follow, a.frames.len()), (BlendMode::Multiply, s.doc.objects.find("Ground").unwrap(), 1));
	let x = &a.frames[0].strokes[0];
	assert!(x.fill && !x.stroke && x.cyclic && (x.material == 1 || again));
	assert!((x.fill_color - glam::Vec4::new(0.37, 0.51, 0.63, 0.7)).abs().max_element() < 1e-5, "{}", x.fill_color);
	assert!(d.materials.len() == 2 || again);
}
/// What the file has no words for is in the lines themselves: shapes, modifiers, drawings that turn into each other.
#[test]
fn drawings_made_here() {
	let (mut s, ..) = open(false);
	let line = |p: &[[f32; 3]], c: Vec4| Stroke { points: p.iter().map(|p| Vec3::from_array(*p)).collect::<Vec<_>>().into(), stroke_color: c, ..Default::default() };
	let red = Vec4::new(0.8, 0.1, 0.1, 0.5);
	let box_ = Stroke { kind: "rectangle".into(), fill: true, stroke: false, fill_color: red, location: Vec3::X * 3.0, ..Default::default() };
	let twice = Modifier { kind: "draw_mirror".into(), ..Modifier::default() };
	let ring = Stroke { points: [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0], [1.0, 1.0, 0.0], [2.0, 1.0, 0.0], [1.0, 2.0, 0.0]].iter().map(|p| Vec3::from_array(*p)).collect::<Vec<_>>().into(), contours: vec![3].into(), cyclic: true, fill: true, ..Default::default() };
	let frame = |frame, tween, strokes: Vec<Stroke>| DrawingFrame { frame, tween, strokes: strokes.into(), ..Default::default() };
	let many: Vec<Stroke> = (0..300).map(|i| line(&[[0.0, i as f32, 0.0], [1.0, i as f32, 0.0]], Vec4::new(i as f32 / 300.0, 0.25, 0.5, 0.75))).collect();
	let layer = |name: &str, frames| DrawingLayer { name: name.into(), frames, ..Default::default() };
	let d = Drawing {
		name: "Own".into(),
		active_layer: "Moves".into(),
		layers: vec![
			DrawingLayer { location: Vec3::new(1.0, 2.0, 3.0), pivot: Vec3::X, rotation: Vec3::Z * 0.5, parent: "All".into(), ..layer("Shapes", vec![frame(1, Interp::Constant, vec![box_, ring])]) },
			DrawingLayer { group: true, location: Vec3::Y, ..layer("All", vec![]) },
			layer("Moves", vec![frame(1, Interp::Linear, vec![line(&[[0.0; 3], [1.0, 0.0, 0.0]], Vec4::W)]), frame(5, Interp::Constant, vec![line(&[[0.0; 3], [1.0, 4.0, 0.0]], Vec4::W)])]),
			DrawingLayer { modifiers: vec![twice], ..layer("Shapes", vec![frame(1, Interp::Constant, vec![line(&[[1.0, 0.0, 0.0], [2.0, 0.0, 0.0]], red)])]) },
			layer("Many", vec![frame(1, Interp::Constant, many)]),
		],
		..Default::default()
	};
	let d = s.doc.drawings.add(d);
	let c = s.doc.active_scene().collection;
	let o = s.doc.objects.add(Object { name: "Own".into(), data: Some(d.into()), ..Default::default() });
	s.doc.collections.get_mut(c).unwrap().objects.push(o);
	let p = std::env::temp_dir().join(format!("r3d-shapes-own-{}.blend", std::process::id()));
	let told = s.run("file.export", json!({ "path": p })).unwrap();
	let (s, _) = read(&p.to_string_lossy());
	if std::env::var("R3D_KEEP").is_err() {
		std::fs::remove_file(&p).unwrap();
	}
	assert!(told["notes"].to_string().contains("Own: what its modifiers do"), "{told}");
	let d = s.doc.drawings.get(object(&s, "Own").data_id::<Drawing>().unwrap()).unwrap();
	let names: Vec<_> = d.layers.iter().map(|l| (l.name.as_str(), l.parent.as_str())).collect();
	assert_eq!(names, [("All", ""), ("Shapes", "All"), ("Moves", ""), ("Shapes.001", ""), ("Many", "")]);
	let l = &d.layers[1];
	// about the pivot, and with the group
	let want = Vec3::new(1.0, 3.0, 3.0) + Vec3::X - glam::Quat::from_rotation_z(0.5) * Vec3::X;
	assert!(l.location.distance(want) < 1e-5 && (l.rotation.z - 0.5).abs() < 1e-5, "{} {}", l.location, l.rotation);
	let (a, b) = (&l.frames[0].strokes[0], &l.frames[0].strokes[1]);
	let mid = a.points.iter().sum::<Vec3>() / a.points.len() as f32;
	assert!(a.points.len() >= 4 && mid.distance(Vec3::X * 3.0) < 1e-4 && a.fill && !a.stroke && a.fill_color == red, "{mid} {}", a.fill_color);
	assert_eq!((b.points.len(), &b.contours[..], b.fill && b.stroke), (6, &[3u32][..], true));
	let l = &d.layers[2];
	assert_eq!(l.frames.iter().map(|f| (f.frame, f.strokes[0].points[1].y)).collect::<Vec<_>>(), [(1, 0.0), (2, 1.0), (3, 2.0), (4, 3.0), (5, 4.0)]);
	assert_eq!(d.layers[3].frames[0].strokes.len(), 2);
	let many = &d.layers[4].frames[0].strokes;
	assert!(d.materials.len() <= 201 && many.len() == 300, "{} {}", d.materials.len(), many.len());
	for (i, x) in many.iter().enumerate() {
		let (own, at) = (x.colors.first().copied().unwrap_or(Vec4::ZERO), Vec3::new(i as f32 / 300.0, 0.25, 0.5));
		let c = x.stroke_color.truncate().lerp(own.truncate(), own.w);
		let a = x.stroke_color.w * x.opacity.first().copied().unwrap_or(1.0);
		assert!(c.distance(at) < 1e-5 && (a - 0.75).abs() < 1e-5, "{i}: {c} {a}");
	}
}
