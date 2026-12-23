# TODO

- [x] Add a 1936 Europe map (historical borders, like HOI4). Borders are our own rules in `tools/gen_map.py` (REGIONS_1936, MODERN_TO_1936); regenerate with `python3 -I tools/gen_map.py data assets/europe_1936.map 1936`.
- [ ] 1936 map details: Danzig is German (it was a Free City), Iceland is Danish, islands like the Dodecanese are too small for a hex; no Spanish Civil War, Ethiopia, or other start-of-game events.
- [x] Map selection: let the player pick which map to play (modern / 1936). Add the 1936 map to `SCENARIOS` in main.rs.
- [x] Terrain for the real-world maps.
- [ ] Microstates (Luxembourg, Andorra, Monaco, ...) are smaller than a hex and currently missing.
- [ ] Feedback when a move order is impossible (e.g. a flash or a message).
- [x] Box selection of divisions (left drag).
- [ ] AI: other countries don't move, attack or declare war yet.
- [ ] Peace deals; occupied provinces currently just change owner.
- [x] Reinforcement: lost strength never comes back.
- [x] Retreats are instant; they should take time like a move.
- [ ] Retreats: a broken division with no safe tile behind it is destroyed even if it isn't really surrounded.
- [x] Countries with islands (e.g. Denmark) can't be fully conquered: walkable shallows now link every island.
- [ ] Naval movement (ships, transports); for now islands are reached over shallows.
- [ ] No game-over screen when the player loses all their land.
