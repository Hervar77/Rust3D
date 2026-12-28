# Runs inside the reference: a rig whose bones have a constraint in every pair of spaces, and where they are then.
#   $REFERENCE -b --factory-startup -P tools/blend_spaces_test.py -- crates/r3d-io/tests/data
import bpy, json, sys

out = sys.argv[sys.argv.index("--") + 1]
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
arm = bpy.data.armatures.new("Rig")
rig = bpy.data.objects.new("Rig", arm)
sc.collection.objects.link(rig)
# away from the middle of the world, so that no two spaces are the same
rig.location, rig.rotation_euler, rig.scale = (1, 2, .5), (.3, -.2, .9), (1.2, 1.2, 1.2)
odd = bpy.data.objects.new("Odd", None)
sc.collection.objects.link(odd)
odd.location, odd.rotation_euler = (.4, -.3, .2), (.5, .1, -.6)

OWN = ("WORLD", "POSE", "LOCAL_WITH_PARENT", "LOCAL", "CUSTOM")
TARGET = OWN[:4] + ("LOCAL_OWNER_ORIENT", "CUSTOM")
cases = [(kind, a, b) for kind in ("COPY_LOCATION", "COPY_ROTATION", "COPY_TRANSFORMS", "LIMIT_LOCATION") for a in OWN for b in (TARGET if kind[0] == "C" else ("WORLD",))]

bpy.context.view_layer.objects.active = rig
bpy.ops.object.mode_set(mode="EDIT")


def bone(name, head, tail, parent=None, roll=0):
    b = arm.edit_bones.new(name)
    b.head, b.tail, b.roll = head, tail, roll
    b.parent = arm.edit_bones[parent] if parent else None


bone("Root", (0, 0, 0), (0, 0, 1))
bone("Goal", (1, 0, 0), (1.2, .3, 1), "Root", .5)
for i in range(len(cases)):
    bone(f"B{i}", (-1, i * .3, 0), (-1.2, i * .3, .8), "Root", .3)
bpy.ops.object.mode_set(mode="OBJECT")

p = rig.pose.bones
for b in p:
    b.rotation_mode, b.rotation_euler, b.location = "XYZ", (.1, .25, -.2), (.05, .1, -.15)
p["Root"].rotation_euler, p["Root"].location = (.2, .4, -.1), (.1, .2, .05)
p["Goal"].rotation_euler, p["Goal"].location = (.5, -.3, .7), (.3, -.2, .4)
for i, (kind, a, b) in enumerate(cases):
    c = p[f"B{i}"].constraints.new(kind)
    c.owner_space = a
    if kind == "LIMIT_LOCATION":
        c.use_min_x = c.use_max_y = c.use_min_z = True
        c.min_x, c.max_y, c.min_z = .2, -.1, .3
    else:
        c.target, c.subtarget, c.target_space = rig, "Goal", b
    if "CUSTOM" in (a, b):
        c.space_object = odd
bpy.context.view_layer.update()
r = rig.evaluated_get(bpy.context.evaluated_depsgraph_get())
with open(out + "/spaces.json", "w", newline="") as f:
    f.write("{\n" + ",\n".join(f'"B{i}": {json.dumps([" ".join(c), [round(x, 5) for v in rig.matrix_world @ r.pose.bones[f"B{i}"].matrix for x in v]])}' for i, c in enumerate(cases)) + "\n}\n")
bpy.ops.wm.save_as_mainfile(filepath=out + "/spaces.blend", compress=True)
