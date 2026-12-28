//! The container of a .blend file, the other way round. Nothing about its structs is written down here: blocks are copied out of
//! a file that has one of everything (data/blend_base.blend, made by tools/blend_base.py) and changed by the names of their fields.
use super::file::{At, File, Leaf};
use super::rna::Got;
use anyhow::Result;
use rustc_hash::FxHashMap;
use serde_json::Value as Json;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, OnceLock};

struct New {
	code: [u8; 4],
	/// address the pointers of the file name it by
	old: u64,
	st: u32,
	count: usize,
	data: Vec<u8>,
	/// the datablock it belongs to
	of: u32,
}
/// A struct in a file that is being made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ref {
	block: u32,
	st: u32,
	o: u32,
}
/// Pointers in a struct, and whether they lead to lists of pointers.
type Pointers = Arc<Vec<(usize, bool)>>;

pub struct Make {
	pub base: &'static File,
	blocks: Vec<New>,
	/// address -> block
	by: FxHashMap<u64, u32>,
	next: u64,
	pointers: FxHashMap<usize, Pointers>,
	names: FxHashMap<String, u32>,
	/// fields that were named and do not exist: mistakes in this program
	pub wrong: Vec<String>,
}

/// One of everything (tools/blend_base.py).
pub fn base() -> &'static File {
	static F: OnceLock<File> = OnceLock::new();
	F.get_or_init(|| File::of(include_bytes!("../../data/blend_base.blend")).expect("the file with one of everything"))
}
impl Make {
	pub fn new() -> Self {
		Make { base: base(), blocks: Vec::new(), by: FxHashMap::default(), next: 0x1000_0000, pointers: FxHashMap::default(), names: FxHashMap::default(), wrong: Vec::new() }
	}
	fn wrong(&mut self, r: Ref, path: &str) {
		let p = &self.base.parts[0];
		let s = format!("{}.{path}", p.types[p.structs[r.st as usize].ty as usize]);
		if !self.wrong.contains(&s) {
			self.wrong.push(s);
		}
	}
	fn add(&mut self, code: [u8; 4], st: u32, count: usize, data: Vec<u8>, of: Option<u32>) -> u32 {
		let i = self.blocks.len() as u32;
		let old = self.next;
		self.next += (data.len() as u64).next_multiple_of(16) + 16;
		self.by.insert(old, i);
		self.blocks.push(New { code, old, st, count, data, of: of.unwrap_or(i) });
		i
	}
	fn pointers(&mut self, st: usize) -> Pointers {
		if let Some(l) = self.pointers.get(&st) {
			return l.clone();
		}
		let p = &self.base.parts[0];
		let mut out = Vec::new();
		for f in &p.structs[st].fields {
			if f.pointer {
				out.extend((0..f.count).map(|i| (f.offset + i * f.size, f.deep)));
			} else if let Some(k) = p.by_type.get(&f.ty) {
				let inner = self.pointers(*k);
				out.extend((0..f.count).flat_map(|i| inner.iter().map(move |(o, d)| (f.offset + i * f.size + o, *d))));
			}
		}
		let l: Pointers = out.into();
		self.pointers.insert(st, l.clone());
		l
	}
	/// Does a struct begin with the two neighbours of a list?
	fn in_list(&self, st: usize) -> bool {
		let p = &self.base.parts[0];
		let mut s = &p.structs[st];
		while let Some(f) = s.fields.first() {
			if f.pointer {
				return f.name == "next";
			}
			match p.by_type.get(&f.ty) {
				Some(k) => s = &p.structs[*k],
				None => return false,
			}
		}
		false
	}

	/// The same block again, on its own. Without an owner it is a datablock.
	fn dup(&mut self, k: usize, of: Option<u32>) -> u32 {
		let p = &self.base.parts[0];
		let b = &p.blocks[k];
		self.add(if of.is_none() { b.code } else { *b"DATA" }, b.st, b.count, p.data[b.start..b.start + b.len].to_vec(), of)
	}
	/// Where a block holds pointers. `deep`: it is a list of nothing else.
	fn places(&mut self, st: u32, len: usize, deep: bool) -> Vec<(usize, bool)> {
		if deep {
			return (0..len / 8).map(|i| (i * 8, false)).collect();
		}
		if st == 0 {
			return vec![];
		}
		let l = self.pointers(st as usize);
		let p = &self.base.parts[0];
		let size = p.sizes[p.structs[st as usize].ty as usize].max(1);
		if l.is_empty() { vec![] } else { (0..len / size).flat_map(|n| l.iter().map(move |(o, d)| (n * size + o, *d))).collect() }
	}
	/// A copy of a block with everything that hangs on it; what it says about other datablocks is empty. `leave`: fields that are
	/// not taken along. Without an owner it is a datablock itself.
	pub fn copy(&mut self, a: &At<'static>, of: Option<Ref>, leave: &[&str]) -> Ref {
		let p = &self.base.parts[0];
		let first = a.block();
		let root = self.dup(first, of.map(|r| self.blocks[r.block as usize].of));
		let r = Ref { block: root, st: p.blocks[first].st, o: 0 };
		if self.in_list(r.st as usize) {
			self.bytes(r, 0, &[0; 16]);
		}
		for f in leave {
			match p.leaf(r.st as usize, f) {
				Some(l) => self.bytes(r, l.offset, &vec![0; l.size * l.count]),
				None => self.wrong(r, f),
			}
		}
		let owner = self.blocks[root as usize].of;
		let mut made: FxHashMap<usize, u32> = [(first, root)].into_iter().collect();
		let mut todo = vec![(first, root, false)];
		while let Some((k, i, deep)) = todo.pop() {
			let b = &p.blocks[k];
			for (o, d) in self.places(b.st, b.len, deep) {
				let at = Ref { block: i, st: b.st, o: 0 };
				let Some(old) = Some(self.eight(at, o)).filter(|k| *k != 0) else { continue };
				let new = p.near(b.part, old).map(|t| t as usize).filter(|t| &p.blocks[*t].code == b"DATA").map_or(0, |t| {
					let n = *made.entry(t).or_insert_with(|| {
						let n = self.dup(t, Some(owner));
						todo.push((t, n, d));
						n
					});
					self.blocks[n as usize].old
				});
				self.bytes(at, o, &new.to_le_bytes());
			}
		}
		r
	}
	/// `n` structs with nothing in them.
	pub fn fresh(&mut self, of: Ref, name: &str, n: usize) -> Ref {
		let of = self.blocks[of.block as usize].of;
		self.empty(*b"DATA", name, n, Some(of))
	}
	/// A datablock with nothing in it.
	pub fn datablock(&mut self, code: &str, name: &str) -> Ref {
		let mut c = [0; 4];
		c[..code.len()].copy_from_slice(code.as_bytes());
		self.empty(c, name, 1, None)
	}
	fn empty(&mut self, code: [u8; 4], name: &str, n: usize, of: Option<u32>) -> Ref {
		let p = &self.base.parts[0];
		let st = match self.names.get(name) {
			Some(s) => *s,
			None => {
				let Some(s) = p.structs.iter().position(|s| p.types[s.ty as usize] == name) else { panic!("the base has no struct {name}") };
				self.names.insert(name.into(), s as u32);
				s as u32
			}
		};
		let size = p.sizes[p.structs[st as usize].ty as usize];
		let block = self.add(code, st, n, vec![0; size * n], of);
		Ref { block, st, o: 0 }
	}
	/// `n` of the structs a pointer is for, behind it.
	pub fn fresh_at(&mut self, r: Ref, path: &str, n: usize) -> Option<Ref> {
		let Some((at, l)) = self.leaf(r, path).filter(|x| x.1.pointer) else {
			self.wrong(r, path);
			return None;
		};
		if n == 0 {
			self.point(r, path, None);
			return None;
		}
		let x = self.fresh(at, l.ty, n);
		self.point(r, path, Some(x));
		Some(x)
	}
	/// Another one of the structs of an array.
	pub fn nth(&self, r: Ref, i: usize) -> Ref {
		let p = &self.base.parts[0];
		Ref { o: r.o + (i * p.sizes[p.structs[r.st as usize].ty as usize]) as u32, ..r }
	}
	/// One of the structs of an array in this one.
	pub fn nth_at(&mut self, r: Ref, path: &str, i: usize) -> Ref {
		let first = self.part(r, path).unwrap_or(r);
		self.nth(first, i)
	}
	pub fn address(&self, r: Ref) -> u64 {
		self.blocks[r.block as usize].old + r.o as u64
	}

	/// Struct and leaf of a path; `>` goes on behind a pointer.
	fn leaf(&self, r: Ref, path: &str) -> Option<(Ref, Leaf<'static>)> {
		let (path, rest) = path.split_once('>').map_or((path, None), |(a, b)| (a, Some(b)));
		let base = self.base;
		let l = base.parts[0].leaf(r.st as usize, path)?;
		match rest {
			None => Some((r, l)),
			Some(rest) => {
				let block = *self.by.get(&self.eight(r, l.offset))?;
				self.leaf(Ref { block, st: self.blocks[block as usize].st, o: 0 }, rest)
			}
		}
	}
	fn eight(&self, r: Ref, o: usize) -> u64 {
		let o = r.o as usize + o;
		u64::from_le_bytes(self.blocks[r.block as usize].data[o..o + 8].try_into().unwrap())
	}
	fn bytes(&mut self, r: Ref, o: usize, b: &[u8]) {
		let o = r.o as usize + o;
		self.blocks[r.block as usize].data[o..o + b.len()].copy_from_slice(b);
	}
	/// Name of its struct.
	pub fn name(&self, r: Ref) -> &'static str {
		let p = &self.base.parts[0];
		&p.types[p.structs[r.st as usize].ty as usize]
	}
	pub fn has(&self, r: Ref, path: &str) -> bool {
		self.leaf(r, path).is_some()
	}
	/// A struct inside of this one, or behind a pointer.
	pub fn part(&mut self, r: Ref, path: &str) -> Option<Ref> {
		let Some((r2, l)) = self.leaf(r, path) else {
			self.wrong(r, path);
			return None;
		};
		if l.pointer {
			let block = *self.by.get(&self.eight(r2, l.offset))?;
			Some(Ref { block, st: self.blocks[block as usize].st, o: 0 })
		} else {
			Some(Ref { st: l.st? as u32, o: r2.o + l.offset as u32, ..r2 })
		}
	}
	/// Members of a list.
	pub fn list(&self, r: Ref, path: &str) -> Vec<Ref> {
		let Some((r, l)) = self.leaf(r, path) else { return vec![] };
		let mut out = Vec::new();
		let mut k = self.eight(r, l.offset);
		while let Some(block) = self.by.get(&k) {
			let x = Ref { block: *block, st: self.blocks[*block as usize].st, o: 0 };
			out.push(x);
			k = self.eight(x, 0);
		}
		out
	}
	pub fn text_of(&self, r: Ref, path: &str) -> String {
		let Some((r, l)) = self.leaf(r, path) else { return String::new() };
		let b: &[u8] = if l.pointer {
			match self.by.get(&self.eight(r, l.offset)) {
				Some(b) => &self.blocks[*b as usize].data,
				None => return String::new(),
			}
		} else {
			let o = r.o as usize + l.offset;
			&self.blocks[r.block as usize].data[o..o + l.count]
		};
		String::from_utf8_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]).into_owned()
	}
	pub fn num_of(&self, r: Ref, path: &str) -> f64 {
		let Some((r, l)) = self.leaf(r, path) else { return 0.0 };
		let o = r.o as usize + l.offset;
		let b = &self.blocks[r.block as usize].data[o..o + l.size];
		match l.ty {
			"float" => f32::from_le_bytes(b.try_into().unwrap()) as f64,
			"double" => f64::from_le_bytes(b.try_into().unwrap()),
			"int" => i32::from_le_bytes(b.try_into().unwrap()) as f64,
			"short" => i16::from_le_bytes(b.try_into().unwrap()) as f64,
			"ushort" => u16::from_le_bytes(b.try_into().unwrap()) as f64,
			"char" | "int8_t" => b[0] as i8 as f64,
			"uchar" | "uint8_t" | "bool" => b[0] as f64,
			_ => 0.0,
		}
	}
	/// One number, in whatever form the field has it.
	pub fn num(&mut self, r: Ref, path: &str, v: impl Into<f64>) {
		self.nums(r, path, [v.into()]);
	}
	/// Numbers that follow each other, also over several fields (r, g, b).
	pub fn nums<T: Into<f64>>(&mut self, r: Ref, path: &str, v: impl IntoIterator<Item = T>) {
		for (i, v) in v.into_iter().enumerate() {
			self.num_at(r, path, i, v.into());
		}
	}
	/// One of several numbers that follow each other.
	pub fn num_at(&mut self, r: Ref, path: &str, i: usize, v: f64) {
		let Some((at, l)) = self.leaf(r, path).filter(|x| !x.1.pointer) else { return self.wrong(r, path) };
		let o = l.offset + i * l.size;
		match l.ty {
			"float" => self.bytes(at, o, &(v as f32).to_le_bytes()),
			"double" => self.bytes(at, o, &v.to_le_bytes()),
			"int64_t" | "uint64_t" => self.bytes(at, o, &(v as i64).to_le_bytes()),
			"int" => self.bytes(at, o, &(v as i64 as i32).to_le_bytes()),
			"short" | "ushort" => self.bytes(at, o, &(v as i64 as i16).to_le_bytes()),
			"char" | "int8_t" | "uchar" | "uint8_t" | "bool" => self.bytes(at, o, &(v as i64 as i8).to_le_bytes()),
			_ => self.wrong(r, path),
		}
	}
	/// Some bits of a number on or off.
	pub fn bits(&mut self, r: Ref, path: &str, mask: i64, on: bool) {
		let v = self.num_of(r, path) as i64;
		self.num(r, path, (if on { v | mask } else { v & !mask }) as f64);
	}
	/// A text in a field of its own length, or behind a pointer.
	pub fn text(&mut self, r: Ref, path: &str, s: &str) {
		let Some((at, l)) = self.leaf(r, path) else { return self.wrong(r, path) };
		if l.pointer {
			let b = [s.as_bytes(), &[0]].concat();
			return self.raw(r, path, b);
		}
		let mut n = s.len().min(l.count - 1);
		while !s.is_char_boundary(n) {
			n -= 1;
		}
		let mut b = s.as_bytes()[..n].to_vec();
		b.resize(l.count, 0);
		self.bytes(at, l.offset, &b);
	}
	/// Plain bytes behind a pointer.
	pub fn raw(&mut self, r: Ref, path: &str, b: Vec<u8>) {
		let Some((at, l)) = self.leaf(r, path).filter(|x| x.1.pointer) else { return self.wrong(r, path) };
		let of = self.blocks[at.block as usize].of;
		let k = self.add(*b"DATA", 0, 1, b, Some(of));
		let k = self.blocks[k as usize].old;
		self.bytes(at, l.offset, &k.to_le_bytes());
	}
	pub fn point(&mut self, r: Ref, path: &str, to: Option<Ref>) {
		let k = to.map_or(0, |t| self.address(t));
		self.point_at(r, path, k);
	}
	pub fn point_at(&mut self, r: Ref, path: &str, address: u64) {
		let Some((at, l)) = self.leaf(r, path).filter(|x| x.1.pointer) else { return self.wrong(r, path) };
		self.bytes(at, l.offset, &address.to_le_bytes());
	}
	/// A list of pointers behind a pointer.
	pub fn point_all(&mut self, r: Ref, path: &str, to: &[Option<Ref>]) {
		if to.is_empty() {
			return self.point(r, path, None);
		}
		let b = to.iter().flat_map(|t| t.map_or(0, |t| self.address(t)).to_le_bytes()).collect();
		self.raw(r, path, b);
	}
	/// Another member at the end of a list.
	pub fn push(&mut self, r: Ref, path: &str, item: Ref) {
		let Some((at, l)) = self.leaf(r, path) else { return self.wrong(r, path) };
		let (k, last) = (self.address(item).to_le_bytes(), self.eight(at, l.offset + 8));
		match self.by.get(&last) {
			Some(b) => {
				let b = Ref { block: *b, st: 0, o: 0 };
				self.bytes(b, 0, &k);
			}
			None => self.bytes(at, l.offset, &k),
		}
		self.bytes(item, 8, &last.to_le_bytes());
		self.bytes(at, l.offset + 8, &k);
	}
	/// A list with these members and no others.
	pub fn relist(&mut self, r: Ref, path: &str, items: &[Ref]) {
		self.clear(r, path);
		for i in items {
			self.bytes(*i, 0, &[0; 16]);
			self.push(r, path, *i);
		}
	}
	/// A list without members.
	pub fn clear(&mut self, r: Ref, path: &str) {
		let Some((at, l)) = self.leaf(r, path) else { return self.wrong(r, path) };
		self.bytes(at, l.offset, &[0; 16]);
	}
	/// The same as `rna::read`, the other way round. False: the value has no word or no place there.
	pub fn put(&mut self, r: Ref, w: &Json, v: &Got) -> bool {
		let Some(field) = w[0].as_str() else { return false };
		match (w[1].as_str().unwrap_or(""), v) {
			("b", Got::Bool(b)) => self.bits(r, field, w[2].as_i64().unwrap_or(0), *b != (w[3] == 1)),
			("B", Got::Bools(l)) => {
				for (x, b) in w[2].as_array().into_iter().flatten().zip(l) {
					self.bits(r, x[0].as_str().unwrap_or(""), x[1].as_i64().unwrap_or(0), *b != (x[2] == 1));
				}
			}
			("i" | "f", Got::Nums(l)) => match w[2].as_u64() {
				Some(n) => self.nums(r, field, l.iter().copied().take(n as usize)),
				None => return false,
			},
			("i", Got::Int(v)) => self.num(r, field, *v as f64),
			("i", Got::Num(v)) => self.num(r, field, v.round()),
			("f", Got::Num(v)) => self.num(r, field, *v),
			("f", Got::Int(v)) => self.num(r, field, *v as f64),
			("x", Got::Num(v)) => self.num(r, field, (v / w[2].as_f64().unwrap_or(1.0)).round()),
			("x", Got::Int(v)) => self.num(r, field, (*v as f64 / w[2].as_f64().unwrap_or(1.0)).round()),
			("e", Got::Word(s)) => {
				let Some(n) = w[2].as_object().and_then(|o| o.get(s)).and_then(Json::as_i64) else { return false };
				match w[3].as_i64() {
					Some(m) => {
						let old = self.num_of(r, field) as i64;
						self.num(r, field, ((old & !m) | n) as f64);
					}
					None => self.num(r, field, n as f64),
				}
			}
			("s", Got::Words(l)) => {
				let Some(o) = w[2].as_object() else { return false };
				for (k, n) in o {
					self.bits(r, field, n.as_i64().unwrap_or(0), l.contains(k));
				}
			}
			("t", Got::Text(s)) => self.text(r, field, s),
			("p", Got::Ref(k)) => self.point_at(r, field, *k),
			_ => return false,
		}
		true
	}

	/// All bytes of a struct that has no pointers.
	pub fn fill(&mut self, r: Ref, b: &[u8]) {
		self.bytes(r, 0, b);
	}
	/// Puts the file on disk.
	pub fn write(mut self, path: &Path) -> Result<u64> {
		let p = &self.base.parts[0];
		let head = p.data[7..9].iter().fold(0, |n, c| n * 10 + (*c - b'0') as usize);
		// ---- what nothing points to any more stays behind
		let mut used = vec![false; self.blocks.len()];
		let mut parts: Vec<Vec<u32>> = Vec::new();
		for i in 0..self.blocks.len() {
			if self.blocks[i].of != i as u32 {
				continue;
			}
			let mut l = Vec::new();
			let mut todo = vec![(i as u32, false)];
			used[i] = true;
			while let Some((k, deep)) = todo.pop() {
				l.push(k);
				let b = &self.blocks[k as usize];
				for (o, d) in self.places(b.st, b.data.len(), deep) {
					let to = self.by.get(&self.eight(Ref { block: k, st: 0, o: 0 }, o)).copied();
					if let Some(t) = to.filter(|t| self.blocks[*t as usize].of == i as u32 && !used[*t as usize]) {
						used[t as usize] = true;
						todo.push((t, d));
					}
				}
			}
			l[1..].sort_unstable();
			parts.push(l);
		}
		if let Some(d) = path.parent() {
			std::fs::create_dir_all(d)?;
		}
		// beside the old file first, so that a full disk does not take it away
		let part = path.with_extension("blend.part");
		let mut out = zstd::stream::write::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&part)?), 3)?;
		out.write_all(&p.data[..head])?;
		let mut block = |code: &[u8; 4], old: u64, st: u32, count: usize, data: &[u8]| -> std::io::Result<()> {
			out.write_all(code)?;
			out.write_all(&st.to_le_bytes())?;
			out.write_all(&old.to_le_bytes())?;
			out.write_all(&(data.len() as u64).to_le_bytes())?;
			out.write_all(&(count as u64).to_le_bytes())?;
			out.write_all(data)
		};
		for b in parts.iter().flatten().map(|k| &self.blocks[*k as usize]) {
			block(&b.code, b.old, b.st, b.count, &b.data)?;
		}
		let dna = p.blocks.iter().find(|b| &b.code == b"DNA1").expect("the base describes its data");
		block(b"DNA1", self.next, dna.st, dna.count, &p.data[dna.start..dna.start + dna.len])?;
		block(b"ENDB", 0, 0, 0, &[])?;
		out.finish()?.into_inner().map_err(|e| e.into_error())?.sync_all()?;
		std::fs::rename(&part, path)?;
		Ok(std::fs::metadata(path)?.len())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn copies_hang_together() {
		let mut m = Make::new();
		let mesh = base().ids("ME").next().unwrap();
		let r = m.copy(&mesh, None, &["key"]);
		m.text(r, "id.name", "MEÜberlängen");
		m.nums(r, "size", [2.0, 3.0, 4.0]);
		assert_eq!(m.num_of(r, "size[2]"), 4.0);
		assert_eq!(m.list(r, "vertex_group_names").len(), 1);
		let g = m.fresh(r, "bDeformGroup", 1);
		m.text(g, "name", "Second");
		m.push(r, "vertex_group_names", g);
		assert_eq!(m.list(r, "vertex_group_names"), [m.list(r, "vertex_group_names")[0], g]);
		assert_eq!(m.text_of(r, "attribute_storage.dna_attributes>name"), ".select_vert");
		m.num(r, "nonsense", 1.0);
		assert_eq!(m.wrong, ["Mesh.nonsense"]);
		let p = std::env::temp_dir().join("r3d_make.blend");
		m.write(&p).unwrap();
		let f = File::open(&p).unwrap();
		let a = f.ids("ME").next().unwrap();
		assert_eq!((a.id(), a.f("size[1]"), a.key("key")), ("Überlängen".to_string(), 3.0, 0));
		assert_eq!(a.list("vertex_group_names").iter().map(|g| g.str("name")).collect::<Vec<_>>(), ["Group", "Second"]);
		assert_eq!(a.array("attribute_storage.dna_attributes").len(), 8);
		assert_eq!(a.array("attribute_storage.dna_attributes")[1].raw("data>data").len(), 36);
		std::fs::remove_file(p).unwrap();
	}
}
