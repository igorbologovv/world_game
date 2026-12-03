# Colibri bees and dragonflies

Enable either population with `IGOR_BEES=1` or `IGOR_DRAGONFLIES=1`. Both flags work with the mesh and Colibri vegetation modes. Starter River is a good starting point for observing both populations.

```sh
IGOR_PLANT_POINTS=1 IGOR_BUTTERFLIES=1 IGOR_BEES=1 IGOR_DRAGONFLIES=1 \
cargo run --release --locked --offline -p world-client -- --spawn starter-river
```

Add `IGOR_INSECT_INSPECT=1` to see every enabled variant in two rows ahead of the camera near the starting location. The left-to-right order is amber honeybee, buff-tailed bumblebee and red-tailed bumblebee in the lower row, then emerald, sapphire, copper and violet dragonflies in the upper row. Inspection uses larger specimens and slows their wingbeats. Press **V** to enter first person or **T** to use the free camera.

Bees hover at flowers and sometimes settle on them, following the same wind displacement as the blossoms. The local population also includes foragers that fly through dry clearings. Dragonflies favor freshwater margins, marsh pools and the coast. Bounded background jobs sample terrain and water and build flight circuits. Each frame evaluates those circuits and sends rigid transforms for the body parts and each of the four wings.

The models use sampled mathematical surfaces with shared point buffers. The plant renderer selects point density by projected area. Thin wing membranes use stable screen-space coverage so scenery shows through in the existing depth-tested point pass. Veins have denser coverage and compound eyes and metallic bodies use separate light responses.

Point-mode ground cover fades from 88 to 120 m. The default point-mode fern range ends at 156 m. Butterflies, bees and dragonflies fade out by 55, 68 and 92 m respectively. Fine features such as facets, hairs and wing veins are best seen up close.
