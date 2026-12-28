# Measurements

`r3d bench` does the same 21 jobs on every machine, with the same input, and prints this table. Your own numbers are welcome in
an issue, together with the names of card and processor.

## How it is measured

- Every job runs five times; the middle one counts. `--repeat` changes that, `--jobs` picks some of them, `--list` names them.
- Nothing is known from the run before: meshes are new copies each time, files are read again.
- Jobs of the graphics card wait until the card is done. Shaders are prepared once before the clock runs.
- Close other programs that use the card. A second one makes every timing worthless.

## Results

2026-12-24, version 0.1.0. Windows 11, RTX 4070 Ti 12 GB, Ryzen 5 5600 (6 cores), 48 GB.

| Job | Time |
|---|---|
| Start without a window, add a cube, quit | 100 ms |
| Subdivision surface, 98k quads, 2 levels | 153 ms |
| Bevel 4,000 cubes, 3 segments | 81 ms |
| Solidify 500k quads | 62 ms |
| Boolean difference of two balls, 328k triangles each | 110 ms |
| Voxel remesh of a ball with bumps, voxel 0.006 | 88 ms |
| Decimate 328k triangles to a tenth | 26 ms |
| Animated armature: 60 bones, 200k vertices, per frame | 2.43 ms |
| The same moved by the graphics card, until it is done | 0.33 ms |
| 10,000 animated objects, per frame | 5.55 ms |
| Edit mode: extrude 98k quads as one region | 88 ms |
| Smart UV project of 328k triangles | 77 ms |
| Save a project with 500k quads | 70 ms |
| Open a project with 500k quads | 49 ms |
| Write GLB, 500k quads | 281 ms |
| Read GLB, 500k quads | 134 ms |
| Write OBJ, 500k quads | 165 ms |
| Read OBJ, 500k quads | 125 ms |
| Undo and redo an extrusion of 98k quads | 0.04 ms |
| Turn the view round 10 million triangles, 1920 x 1080, per picture | 26 ms |
| Path tracing, 1920 x 1080, 256 samples | 557 ms |

The path traced scene has five objects of metal, glass, plastic and matt stuff under two area lamps, with 8 bounces and no
denoiser. With the denoiser a picture takes about 0.1 s longer. The first time, while the driver prepares it, it can
take several seconds: 2 to 10 s have been measured on this machine.

## Beside other programs

2026-12-24, on the machine above. Blender 5.2.2, three.js r187 with three-gpu-pathtracer 0.0.31 in Chrome, Rust3D 0.1.0. One film of
48 pictures, 1920 x 1080: a turning knot of gold, balls of glass and lacquer, a vase, 128 beads on a table of wood, two area lamps, a
moving camera. The film is in the [README](../README.md#speed).

| | First picture | Each further one | Whole film | Memory | Of the card |
|---|---|---|---|---|---|
| Blender, Cycles | 14.7 s | 6.85 s | 337 s | 3.8 GB | 2.5 GB |
| Rust3D, path tracer | 15.2 s | 2.04 s | 111 s | 2.8 GB | 1.6 GB |
| three.js, path tracer | 24.0 s | 15.45 s | 750 s | 4.1 GB | 1.0 GB |
| Blender, EEVEE | 13.8 s | 0.63 s | 43.7 s | 3.4 GB | 1.5 GB |
| Rust3D, real time | 8.3 s | 0.13 s | 14.4 s | 2.5 GB | 1.2 GB |
| three.js, WebGPU | 7.3 s | 0.12 s | 13.0 s | 2.9 GB | 0.5 GB |

- The scene was built once; all three got the same meshes, materials, pictures, lamps and camera. All of them handed over linear
  light, and one script developed the pictures.
- Path tracers: 256 samples for every pixel, none left out where it is clean already, 12 bounces, Open Image Denoise on the card.
- Real time: EEVEE with 64 samples and its ray tracing switched on, Rust3D with 16 samples and the denoiser, three.js with its
  ordinary renderer and no added effects.
- Every program ran once before, so that its shaders were ready on the disk. Nothing else used the card.
- For a single small picture Cycles is done first: 2.7 s against 10.3 s, because the denoiser takes 7 to 10 s to start here.
- Without a denoiser and with the same samples, the noise of Cycles and Rust3D is the same (2.75 and 2.73 at 256 samples, in steps of 0
  to 255), that of three.js is higher (3.52).
