"""One of everything a .blend file is made of, as it is before anybody touches it. Our writer copies the things in here and changes what
is different, so that every setting we know nothing about has the value it always has.

Run with:  $REFERENCE -b --factory-startup -P tools/blend_base.py -- crates/r3d-io/data/blend_base.blend

Everything is made through the public Python API; the file is what the program writes for a user.
"""
import bpy, os, sys, tempfile
import zstandard

OUT = sys.argv[sys.argv.index("--") + 1]
bpy.ops.wm.read_factory_settings(use_empty=True)
keep = set()


def add(x):
    keep.add(x)
    return x


sc = add(bpy.context.scene)
sc.name = "Scene"
sc.timeline_markers.new("Marker", frame=1)
box = add(bpy.data.collections.new("Collection"))
sc.collection.children.link(box)

# ---- things in the scene
me = add(bpy.data.meshes.new("Mesh"))
me.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [], [(0, 1, 2)])
kit = add(bpy.data.objects.new("Kit", me))
box.objects.link(kit)
bare = add(bpy.data.objects.new("Bare", None))
box.objects.link(bare)
kit.vertex_groups.new(name="Group")
kit.shape_key_add(name="Basis")
kit.shape_key_add(name="Key")
keep.add(me.shape_keys)
for t in bpy.types.Modifier.bl_rna.properties["type"].enum_items:
    try:
        m = kit.modifiers.new(t.identifier, t.identifier)
    except (TypeError, RuntimeError):
        m = None
    if m and hasattr(m, "filepath") and m.filepath:
        m.filepath = "//cache_ocean"
    print("modifier", t.identifier, m is not None)
for t in bpy.types.Constraint.bl_rna.properties["type"].enum_items:
    c = bare.constraints.new(t.identifier)
    c.name = t.identifier
    if t.identifier == "ARMATURE":
        c.targets.new()

cu = add(bpy.data.curves.new("Curve", "CURVE"))
for kind in ("BEZIER", "POLY", "NURBS"):
    cu.splines.new(kind)
add(bpy.data.curves.new("Text", "FONT"))
for kind in ("POINT", "SUN", "SPOT", "AREA"):
    add(bpy.data.lights.new(kind, kind))
add(bpy.data.cameras.new("Camera"))
add(bpy.data.lattices.new("Lattice"))
add(bpy.data.speakers.new("Speaker"))
add(bpy.data.metaballs.new("Meta")).elements.new()
add(bpy.data.volumes.new("Volume"))
add(bpy.data.worlds.new("World"))
add(bpy.data.materials.new("Material"))
add(bpy.data.texts.new("Words")).write("one\ntwo")
add(bpy.data.images.new("Made", 2, 2))
add(bpy.data.grease_pencils.new("Drawing"))
ink = add(bpy.data.materials.new("Ink"))
bpy.data.materials.create_gpencil_data(ink)
hair = add(bpy.data.hair_curves.new("Hair"))
hair.add_curves([2])
# a picture of a file, also when it cannot be found
path = os.path.join(tempfile.gettempdir(), "r3d_base.png")
picture = bpy.data.images.new("Picture", 2, 2)
picture.save(filepath=path)
beside = add(bpy.data.images.load(path))
(beside.name, beside.filepath) = ("Beside", "//picture.png")
os.remove(path)

# ---- bones
arm = add(bpy.data.armatures.new("Armature"))
rig = add(bpy.data.objects.new("Rig", arm))
box.objects.link(rig)
bpy.context.view_layer.objects.active = rig
bpy.ops.object.mode_set(mode="EDIT")
b = arm.edit_bones.new("Bone")
b.tail = (0, 0, 1)
bpy.ops.object.mode_set(mode="OBJECT")
arm.collections.new("Bones").assign(arm.bones["Bone"])

# ---- motion
a = add(bpy.data.actions.new("Action"))
rig.animation_data_create().action = a
rig.keyframe_insert("location", index=0, frame=1)
c = a.layers[0].strips[0].channelbags[0].fcurves[0]
for t in bpy.types.FModifier.bl_rna.properties["type"].enum_items:
    try:
        c.modifiers.new(t.identifier)
    except (TypeError, RuntimeError):
        print("no curve modifier", t.identifier)
tr = rig.animation_data.nla_tracks.new()
tr.name = "Track"
tr.strips.new("Strip", 1, a)
d = rig.driver_add("scale", 0)
v = d.driver.variables.new()
v.name = "var"
v2 = d.driver.variables.new()
v2.name = "distance"
v2.type = "LOC_DIFF"

# ---- one of every node; a group with one of every kind of socket on both sides
SOCKETS = ("Float", "Int", "Bool", "Vector", "Color", "Rotation", "Matrix", "String", "Menu", "Object", "Image", "Collection", "Material", "Geometry", "Bundle", "Closure", "Shader", "Font", "Sound")
ENDS = {"GeometryNodeSimulationInput": "GeometryNodeSimulationOutput", "GeometryNodeRepeatInput": "GeometryNodeRepeatOutput", "GeometryNodeForeachGeometryElementInput": "GeometryNodeForeachGeometryElementOutput", "NodeClosureInput": "NodeClosureOutput"}
for name, kind, what in (("shader", "ShaderNodeTree", "ShaderNode"), ("geometry", "GeometryNodeTree", "GeometryNode"), ("compositor", "CompositorNodeTree", "CompositorNode")):
    zoo = add(bpy.data.node_groups.new(name + " zoo", kind))
    for t in SOCKETS:
        for side in ("INPUT", "OUTPUT"):
            try:
                zoo.interface.new_socket(t, in_out=side, socket_type="NodeSocket" + t)
            except TypeError:
                print(name, "has no", t)
    zoo.interface.new_panel("Panel")
    g = add(bpy.data.node_groups.new(name, kind))
    n = g.nodes.new(what + "Group")
    n.node_tree = zoo
    zoo.nodes.new("NodeGroupInput")
    zoo.nodes.new("NodeGroupOutput")
    made = 0
    for id in sorted(x for x in dir(bpy.types) if x.startswith(("ShaderNode", "GeometryNode", "FunctionNode", "CompositorNode", "Node"))):
        if id.endswith("NodeGroup") or id in ("NodeGroupInput", "NodeGroupOutput"):
            continue
        try:
            n = g.nodes.new(id)
        except (RuntimeError, TypeError):
            continue
        n.name = id
        made += 1
    for a_, b_ in ENDS.items():
        if a_ in g.nodes and b_ in g.nodes:
            g.nodes[a_].pair_with_output(g.nodes[b_])
    print(name, made, "nodes")

path = os.path.join(tempfile.gettempdir(), "r3d_base.blend")
bpy.data.libraries.write(path, keep, fake_user=False, compress=False)
raw = open(path, "rb").read()
os.remove(path)
# the file knows where it was written: that is nobody's business
for p in (path, path.replace("\\", "/")):
    raw = raw.replace(p.encode(), b"\0" * len(p.encode()))
home = os.path.basename(os.path.expanduser("~")).encode()
i = raw.lower().find(home.lower())
assert i < 0, "a name of this computer is left in the file: %r" % raw[max(i - 80, 0):i + 80]
open(OUT, "wb").write(zstandard.ZstdCompressor(level=22).compress(raw))
print("made", len(raw), "->", os.path.getsize(OUT))
