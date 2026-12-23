# TODO

- [ ] Add a 1936 Europe map (historical borders, like HOI4).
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
