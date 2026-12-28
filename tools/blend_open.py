# Runs inside the reference: opens a file that was written here and says how far it is from what the reference made of the
# original. The files are left behind by the tests, in the folder for temporary files:
#   R3D_KEEP=1 cargo test --profile fast -p r3d-io --test blend --test blend_nodes
#   $REFERENCE -b --factory-startup -P tools/blend_open.py -- written.blend crates/r3d-io/tests/data/motion.json
import bpy, json, sys

path, want = sys.argv[sys.argv.index("--") + 1:][:2]
bpy.ops.wm.open_mainfile(filepath=path)
sc = bpy.context.scene
want = json.load(open(want))
bad, count = {}, 0


def off(name, frame, d):
    if d > 2e-3:
        bad.setdefault(name, []).append((int(frame), round(d, 4)))


for o in sc.objects:
    o.update_tag()
for frame in range(1, max(map(int, want)) + 1):
    sc.frame_set(frame)
    if str(frame) not in want:
        continue
    dg = bpy.context.evaluated_depsgraph_get()
    for name, w in want[str(frame)].items():
        count += 1
        if name == "energy":
            got = [bpy.data.objects["Lamp"].evaluated_get(dg).data.energy]
        elif name == "cam":
            c = bpy.data.objects["Cam"].evaluated_get(dg).data
            got = [c.lens, c.shift_x, c.dof.aperture_fstop]
        else:
            o, _, bone = name.partition("/")
            o = bpy.data.objects.get(o)
            if o is None:
                bad[name] = "is not there"
                continue
            e = o.evaluated_get(dg)
            if w and isinstance(w[0], list):
                got = [x for v in e.to_mesh().vertices for x in v.co]
                w = [x for v in w for x in v]
            else:
                m = e.matrix_world
                if bone:
                    m = e.pose.bones[bone].matrix
                got = [x for row in m for x in row]
        off(name, frame, max((abs(a - b) for a, b in zip(got, w)), default=0) if len(got) == len(w) else 1e9)
print("##", count, "values,", len(bad), "differ")
for k, v in bad.items():
    print("##", k, v)
