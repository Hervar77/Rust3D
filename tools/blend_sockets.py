"""Which sockets a node of a .blend file has with which settings, for our writer: a file says so of every socket, and the program does not
ask again when it opens one.

Run with:  $REFERENCE -b --factory-startup -P tools/blend_sockets.py -- crates/r3d-io/data/blend_sockets.json

Everything comes from the public Python API. Of every node the settings are found that change its sockets, alone or two together; then all
their words are tried with each other. A line of the result has the settings, all sockets that were seen (side, identifier, name, type)
and for every list of sockets the words that lead to it.
"""
import bpy, itertools, json, sys

OUT = sys.argv[sys.argv.index("--") + 1]
bpy.ops.wm.read_factory_settings(use_empty=True)
trees = {"shader": "ShaderNodeTree", "geometry": "GeometryNodeTree", "compositor": "CompositorNodeTree"}
trees = {k: bpy.data.node_groups.new(k, t) for k, t in trees.items()}
BASE = {p.identifier for p in bpy.types.Node.bl_rna.properties}


def state(n):
    return tuple((side, s.identifier, s.name, s.bl_idname) for side, l in (("i", n.inputs), ("o", n.outputs)) for s in l if s.enabled)


def words(n, p):
    if p.type == "BOOLEAN" and not p.is_array:
        return [False, True]
    if p.type != "ENUM" or p.is_enum_flag:
        return []
    old, out = getattr(n, p.identifier), []
    for w in [x.identifier for x in p.enum_items]:
        try:
            setattr(n, p.identifier, w)
            out.append(w)
        except TypeError:
            pass
    put(n, {p.identifier: old})
    return out


def put(n, d):
    """One setting may only take a word once another has let go of its own."""
    for _ in d:
        for k, v in d.items():
            try:
                setattr(n, k, v)
            except TypeError:
                pass
        if all(getattr(n, k) == v for k, v in d.items()):
            return True
    return not d


def deciding(n):
    """All settings with a choice, and those of them that change the sockets, alone or two together."""
    props = {p.identifier: words(n, p) for p in n.bl_rna.properties if p.identifier not in BASE and not p.is_readonly}
    props = {k: v for k, v in props.items() if len(v) > 1}
    start = {k: getattr(n, k) for k in props}
    first = state(n)
    by = set()
    for a in props:
        for va in props[a]:
            put(n, {a: va})
            one = state(n)
            if one != first:
                by.add(a)
            for b in props:
                if b == a or {a, b} <= by:
                    continue
                for vb in props[b]:
                    put(n, {b: vb})
                    if state(n) != one:
                        by.add(b)
                put(n, {b: start[b]})
        put(n, start)
    return props, by


res, count = {}, 0
for id in sorted(x for x in dir(bpy.types) if x.startswith(("ShaderNode", "GeometryNode", "FunctionNode", "CompositorNode", "Node"))):
    # the same node may have more words in one kind of tree than in another
    there = []
    for tree in trees.values():
        try:
            n = tree.nodes.new(id)
        except (RuntimeError, TypeError):
            continue
        there.append((tree, n, *deciding(n)))
    keys = {k for _, _, _, by in there for k in by}
    if keys:
        by = [p.identifier for p in there[0][1].bl_rna.properties if p.identifier in keys]
        seen, on, done = [], {}, set()
        for _, n, props, _ in there:
            for combo in itertools.product(*(props.get(k, [getattr(n, k)]) for k in by)):
                if combo in done or not put(n, dict(zip(by, combo))):
                    continue
                done.add(combo)
                l = state(n)
                seen += [s for s in l if s not in seen]
                key = " ".join(str(seen.index(s)) for s in l)
                on.setdefault(key, []).append(",".join(str(w).lower() for w in combo))
                count += 1
        res[id] = {"by": by, "sockets": seen, "on": on}
    for tree, n, *_ in there:
        tree.nodes.remove(n)
with open(OUT, "w", newline="") as f:
    f.write("{\n" + ",\n".join(json.dumps(k) + ":" + json.dumps(res[k], separators=(",", ":")) for k in sorted(res)) + "\n}\n")
print("NODES:", len(res), "ways:", count)
