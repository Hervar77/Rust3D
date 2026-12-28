//! How thick a body is: from points all over its surface straight inwards to where it ends.
use crate::bvh::{Hit, Tris};
use glam::{Mat4, Vec3};
use r3d_core::Mesh;
use rayon::prelude::*;

/// One place where the wall was measured.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
	pub face: u32,
	pub thickness: f32,
	pub from: Vec3,
	pub to: Vec3,
	/// share of the surface it speaks for
	pub area: f32,
	/// both sides run together at a steep angle: the edge of a block, no wall
	pub corner: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Walls {
	pub spots: Vec<Spot>,
	/// surface with nothing behind it, as with a sheet or beside a hole
	pub bare: f64,
	pub area: f64,
	/// edges that do not have exactly two faces turned the same way
	pub open: usize,
	pub inside_out: bool,
}

/// Edges that do not have exactly two faces turned the same way, and whether a closed body is inside out.
pub fn faults(m: &Mesh) -> (usize, bool) {
	let mut sides = vec![(0u32, 0i32); m.edges.len()];
	for f in 0..m.faces() {
		for c in m.face_range(f) {
			let e = m.corner_edges[c] as usize;
			sides[e].0 += 1;
			sides[e].1 += if m.edges[e][0] == m.corner_verts[c] { 1 } else { -1 };
		}
	}
	let open = sides.iter().filter(|s| s.0 != 0 && **s != (2, 0)).count();
	let mut v = 0.0f64;
	m.triangulate(|_, t| {
		let [a, b, c] = t.map(|c| m.positions[m.corner_verts[c as usize] as usize].as_dvec3());
		v += a.dot(b.cross(c));
	});
	(open, open == 0 && v < 0.0)
}

/// Triangles ready for measuring, moved to the origin so that places far out lose no digits.
pub struct Body {
	tree: Tris,
	/// corners, direction inwards and face of every triangle
	t: Vec<([Vec3; 3], Vec3, u32)>,
	area: Vec<f32>,
	middle: Vec3,
	size: f32,
	open: usize,
	inside_out: bool,
}
impl Body {
	/// `w` leads into the space that is measured in.
	pub fn new(m: &Mesh, w: Mat4) -> Body {
		let p: Vec<Vec3> = m.positions.par_iter().map(|p| w.transform_point3(*p)).collect();
		let (lo, hi) = p.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
		let (middle, size) = if p.is_empty() { (Vec3::ZERO, 0.0) } else { ((lo + hi) * 0.5, (hi - lo).length()) };
		let (open, inside_out) = faults(m);
		// a mirrored body keeps its faces, but they turn the other way
		let turn = if inside_out != (w.determinant() < 0.0) { 1.0 } else { -1.0 };
		let (c, f) = m.tris();
		let t: Vec<_> = c.par_iter().zip(&f).map(|(c, f)| {
			let t = c.map(|c| p[m.corner_verts[c as usize] as usize] - middle);
			let n = (t[1] - t[0]).cross(t[2] - t[0]);
			(t, n * turn, *f)
		}).collect();
		let area = t.par_iter().map(|t| t.1.length() * 0.5).collect();
		let t: Vec<_> = t.into_par_iter().map(|(t, n, f)| (t, n.normalize_or_zero(), f)).collect();
		let tree = Tris::new(&t.iter().map(|t| t.0).collect::<Vec<_>>());
		Body { tree, t, area, middle, size, open, inside_out }
	}
	/// Where a wall ends that begins at a point of triangle `i`. The way in and the ways out are counted, so that
	/// bodies that overlap or lie on each other are one.
	fn through(&self, i: usize, p: Vec3) -> Option<(f32, u32)> {
		let d = self.t[i].1;
		let back = self.size * 1e-6;
		for tilt in [Vec3::ZERO, d.any_orthonormal_vector() * 1e-4] {
			let d = (d + tilt).normalize();
			let mut l = self.tree.ray_all(p - d * back, d, f32::MAX);
			l.retain(|h| h.tri != i as u32);
			l.sort_unstable_by(|a, b| a.t.total_cmp(&b.t));
			let out = |h: &Hit| self.t[h.tri as usize].1.dot(d) < 0.0;
			// a ray through the seam of two triangles meets both
			l.dedup_by(|b, a| (b.t - a.t).abs() <= back && out(a) == out(b) && a.w.min_element() < 1e-3 && b.w.min_element() < 1e-3);
			let depth: i32 = l.iter().map(|h| if out(h) { 1 } else { -1 }).sum();
			if depth == 1 {
				let mut k = 1;
				for h in &l {
					k -= if out(h) { 1 } else { -1 };
					if k <= 0 {
						return Some(((h.t - back).max(0.0), h.tri));
					}
				}
			}
			if self.open > 0 {
				return l.iter().find(|h| out(h)).map(|h| ((h.t - back).max(0.0), h.tri));
			}
		}
		None
	}
	fn spot(&self, i: usize, p: Vec3, area: f32, corner: f32) -> Option<Spot> {
		let (t, j) = self.through(i, p)?;
		let (d, face) = (self.t[i].1, self.t[i].2);
		let lean = d.dot(-self.t[j as usize].1).clamp(-1.0, 1.0).acos();
		Some(Spot { face, thickness: t, from: p + self.middle, to: p + d * t + self.middle, area, corner: lean > corner })
	}
	/// Measure at every face, and at `samples` more places spread evenly over the surface. Sides that meet at more than
	/// `corner` radians are no wall.
	pub fn measure(&self, samples: usize, corner: f32) -> Walls {
		let area: f64 = self.area.iter().map(|a| *a as f64).sum();
		let per = samples as f64 / area.max(f64::MIN_POSITIVE);
		// the last little bit of an angle is rounding
		let corner = corner + 1e-3;
		let spots: Vec<(Option<Spot>, f32)> = (0..self.t.len()).into_par_iter().filter(|i| self.area[*i] > 0.0).flat_map_iter(|i| {
			let [a, b, c] = self.t[i].0;
			let more = (self.area[i] as f64 * per) as usize;
			let share = self.area[i] / (1 + more) as f32;
			// a wall that gets thinner is thinnest at the ends of a face
			let ends = if more > 0 { 3 } else { 0 };
			(0..1 + more + ends).map(move |k| {
				let (w, share) = match k {
					0 => (Vec3::splat(1.0 / 3.0), share),
					k if k <= more => {
						// the sequence R2 of Martin Roberts, folded into the triangle
						let (u, v) = ((0.5 + k as f64 * 0.754_877_666_246_692_8).fract() as f32, (0.5 + k as f64 * 0.569_840_290_998_053_3).fract() as f32);
						let (u, v) = if u + v > 1.0 { (1.0 - u, 1.0 - v) } else { (u, v) };
						(Vec3::new(1.0 - u - v, u, v), share)
					}
					k => {
						let mut w = Vec3::splat(0.002);
						w[k - more - 1] = 0.996;
						(w, 0.0)
					}
				};
				(self.spot(i, a * w.x + b * w.y + c * w.z, share, corner), share)
			})
		}).collect();
		let bare = spots.iter().filter(|s| s.0.is_none()).map(|s| s.1 as f64).sum();
		Walls { spots: spots.into_iter().filter_map(|s| s.0).collect(), bare, area, open: self.open, inside_out: self.inside_out }
	}
	/// The surface in about `n` pieces of one size and the thickness behind each; none where there is no wall.
	pub fn patches(&self, n: usize, corner: f32) -> Vec<([Vec3; 3], Option<f32>)> {
		let per = n as f32 / self.area.iter().sum::<f32>().max(f32::MIN_POSITIVE);
		(0..self.t.len()).into_par_iter().filter(|i| self.area[*i] > 0.0).flat_map_iter(|i| {
			let [a, b, c] = self.t[i].0;
			let k = (self.area[i] * per).sqrt().ceil().clamp(1.0, 256.0) as usize;
			let at = move |x: usize, y: usize| a + ((b - a) * x as f32 + (c - a) * y as f32) / k as f32;
			(0..k).flat_map(move |y| (0..k - y).flat_map(move |x| {
				let up = [at(x, y), at(x + 1, y), at(x, y + 1)];
				[Some(up), (x + y + 1 < k).then(|| [at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)])]
			})).flatten().map(move |t| {
				let s = self.spot(i, (t[0] + t[1] + t[2]) / 3.0, 0.0, corner).filter(|s| !s.corner);
				(t.map(|p| p + self.middle), s.map(|s| s.thickness))
			})
		}).collect()
	}
	/// The wall under one point of the surface.
	pub fn at(&self, p: Vec3) -> Option<Spot> {
		let h = self.tree.nearest(p - self.middle, f32::MAX)?;
		self.spot(h.tri as usize, h.point, 0.0, f32::MAX)
	}
}
impl Walls {
	/// The thinnest wall.
	pub fn least(&self) -> Option<&Spot> {
		self.spots.iter().filter(|s| !s.corner).min_by(|a, b| a.thickness.total_cmp(&b.thickness))
	}
	/// Share of the surface behind which two sides only meet.
	pub fn corners(&self) -> f64 {
		self.spots.iter().filter(|s| s.corner).map(|s| s.area as f64).sum::<f64>() / self.area.max(f64::MIN_POSITIVE)
	}
	/// Thicknesses that these shares of the surface stay below, and the mean.
	pub fn spread(&self, shares: &[f64]) -> (Vec<f32>, f64) {
		let mut l: Vec<(f32, f64)> = self.spots.iter().filter(|s| !s.corner && s.area > 0.0).map(|s| (s.thickness, s.area as f64)).collect();
		l.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
		let all: f64 = l.iter().map(|x| x.1).sum();
		let at = |q: f64| {
			let mut sum = 0.0;
			l.iter().find(|x| { sum += x.1; sum >= q * all }).or(l.last()).map_or(0.0, |x| x.0)
		};
		(shares.iter().map(|q| at(*q)).collect(), l.iter().map(|x| x.0 as f64 * x.1).sum::<f64>() / all.max(f64::MIN_POSITIVE))
	}
	/// Faces with a wall below `limit`, and how much surface that is.
	pub fn thin(&self, limit: f32) -> (Vec<u32>, f64) {
		// what is exactly as thick as asked for passes
		let l = self.spots.iter().filter(|s| !s.corner && s.thickness < limit * (1.0 - 1e-5));
		let (mut f, mut area) = (Vec::new(), 0.0);
		for s in l {
			f.push(s.face);
			area += s.area as f64;
		}
		f.sort_unstable();
		f.dedup();
		(f, area)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{objects::as_mesh, prim, testing::{run, session}};
	use serde_json::json;
	const CORNER: f32 = 0.698;
	fn hollow(thick: f32) -> Mesh {
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "modifier.add", json!({ "object": "Thing", "kind": "solidify", "params": { "thickness": thick, "use_even_offset": true } }));
		let o = s.object("Thing").unwrap();
		as_mesh(&s, o).unwrap()
	}
	#[test]
	fn known_bodies() {
		let cube = Body::new(&prim::cube(2.0), Mat4::IDENTITY).measure(500, CORNER);
		assert!((cube.least().unwrap().thickness - 2.0).abs() < 1e-5 && cube.bare == 0.0 && cube.spots.iter().all(|s| !s.corner), "{cube:?}");
		// scaled and far away, and mirrored
		for x in [3.0f32, -3.0] {
			let w = Mat4::from_translation(Vec3::new(5000.0, 20.0, 0.0)) * Mat4::from_scale(Vec3::new(x, 1.0, 0.5));
			let c = Body::new(&prim::cube(2.0), w).measure(500, CORNER);
			let (p, _) = c.spread(&[0.0, 1.0]);
			assert!((p[0] - 1.0).abs() < 1e-3 && (p[1] - 6.0).abs() < 1e-3 && c.bare == 0.0, "{p:?}");
		}
		let ball = Body::new(&prim::uv_sphere(1.0, 64, 32), Mat4::IDENTITY).measure(2000, CORNER);
		let (p, mean) = ball.spread(&[0.05, 0.95]);
		assert!(p[0] > 1.97 && p[1] < 2.001 && (mean - 1.99).abs() < 0.01, "{p:?} {mean}");
	}
	#[test]
	fn a_hollow_box_has_thin_walls_from_both_sides() {
		let m = hollow(0.1);
		let b = Body::new(&m, Mat4::IDENTITY);
		let w = b.measure(5000, CORNER);
		let (p, _) = w.spread(&[0.01, 0.5]);
		assert!((w.least().unwrap().thickness - 0.1).abs() < 1e-4 && (p[1] - 0.1).abs() < 1e-4, "{:?} {p:?}", w.least());
		assert_eq!(w.thin(0.1).0.len(), 0);
		assert_eq!(w.thin(0.12).0.len(), m.faces());
		// in the rest the way inwards runs along a wall
		let l = b.patches(2000, CORNER);
		let thin = l.iter().filter(|p| p.1.is_some_and(|t| (t - 0.1).abs() < 1e-4)).count() as f64 / l.len() as f64;
		assert!((1000..6000).contains(&l.len()) && (0.85..0.93).contains(&thin), "{} {thin}", l.len());
		let s = b.at(Vec3::new(0.2, -0.3, 1.0)).unwrap();
		assert!((s.thickness - 0.1).abs() < 1e-4 && (s.to.z - s.from.z).abs() > 0.09, "{s:?}");
	}
	#[test]
	fn overlapping_bodies_are_one_and_sheets_have_no_wall() {
		// two blocks pushed half into each other: 3 long
		let c = prim::cube(2.0);
		let m = crate::flat::join(&[(&c, Mat4::IDENTITY), (&c, Mat4::from_translation(Vec3::X))]);
		let w = Body::new(&m, Mat4::IDENTITY).measure(2000, CORNER);
		let (p, _) = w.spread(&[0.0, 1.0]);
		assert!((p[0] - 2.0).abs() < 1e-5 && (p[1] - 3.0).abs() < 1e-5, "{p:?}");
		let w = Body::new(&prim::grid(1.0, 3, 3), Mat4::IDENTITY).measure(100, CORNER);
		assert!(w.spots.is_empty() && (w.bare - w.area).abs() < 1e-6 && w.open > 0);
		let mut m = prim::cube(1.0);
		r3d_core::commands::flip_faces(&mut m);
		let w = Body::new(&m, Mat4::IDENTITY).measure(100, CORNER);
		assert!(w.inside_out && (w.least().unwrap().thickness - 1.0).abs() < 1e-5);
	}
	#[test]
	fn corners_are_no_walls_but_blades_are() {
		// a prism with sides of 60 degrees, and a blade of 20
		let prism = |half: f32| {
			let p = |y: f32| [Vec3::new(-half, y, 0.0), Vec3::new(half, y, 0.0), Vec3::new(0.0, y, 3f32.sqrt())];
			Mesh::from_faces("Prism", [p(0.0), p(4.0)].concat(), &[&[0, 1, 2][..], &[5, 4, 3], &[1, 0, 3, 4], &[2, 1, 4, 5], &[0, 2, 5, 3]])
		};
		let w = Body::new(&prism(1.0), Mat4::IDENTITY).measure(3000, CORNER);
		assert!((w.least().unwrap().thickness - 4.0).abs() < 1e-3 && w.corners() > 0.5, "{:?}", w.least());
		let w = Body::new(&prism(0.3), Mat4::IDENTITY).measure(3000, CORNER);
		assert!(w.least().unwrap().thickness < 0.02, "{:?}", w.least());
	}
}
