# Stock benchmark route validation

[design, #4973] The camera keys in
`engine/nvforever/src/benchmark/vanilla.toml` are authored viewpoints. The camera
travels at eye height with cubic easing along each straight segment. Conditions
and the report contract are in [benchmark mode](../design/benchmark-mode.md).

[documented] The existing [camera notes](camera.md) and [world notes](world.md)
describe the game axes, camera conventions, cells and terrain. The existing
`fnvtool` commands read the owning cells, authored placements, landscape height
maxima and nearby navmesh triangles directly from the supplied load order.

[observed] On 2026-11-28, the exterior keys were checked with `fnvtool world cells`
and `fnvtool world heights` on the base game master alone. Each exterior key
lies above the maximum stored terrain height for its cell. Samples spaced across
the segments met the same check. The Mojave route crosses six mapped cells.
`fnvtool nav near` in `GSProspectorSaloonInterior` put all three Saloon keys
roughly 69–75 game units above the neighboring navmesh vertices. This checks the
floor. Screenshots check foreground geometry, which can extend above the terrain
or around the navmesh.

[observed] Static NVForever captures from the stock install were reviewed from the
authored keys. They show the road below Doc Mitchell's hill, the Saloon exterior
and the Goodsprings horizon, the signs at Gomorrah, the Tops and Lucky 38, the
Freeside perimeter, the aisle behind the Saloon bar, and Hoover Dam's wall,
reservoir and canyon. Captures and source data stay outside the repository.

[observed] The TTW routes were authored against the TTW masters using the same
read-only `fnvtool world cells`, `world heights` and `world refs` queries.
The reviewed waypoint captures show Megaton from its crater rim, the Mall
facing the Capitol, and the Capital Wasteland route toward the Super-Duper Mart.
The TTW captures and load order remain external to the source tree.
