# TODO

- 1936 map details: Danzig is German (it was a Free City), Iceland is Danish, islands like the Dodecanese are too small for a hex; no Spanish Civil War, Ethiopia, or other start-of-game events.
- Microstates (Luxembourg, Andorra, Monaco, ...) are smaller than a hex and currently missing.
- Feedback when a move order is impossible (e.g. a flash or a message).
- AI: countries at war hold their front and attack, but none ever declares war, and none changes its production (it keeps the default shares).
- Peace deals; occupied provinces currently just change owner.
- Retreats: a broken division with no safe tile behind it is destroyed even if it isn't really surrounded.
- Naval movement (ships, transports); for now islands are reached over shallows.
- Multiplayer: the game ends only when everyone leaves; the host can't start a new one while others play.
- Multiplayer: a player who reloads the page has to pick their country again (it's free for anyone meanwhile).
- Multiplayer: no player names or chat.
- Training time: a newly built division should train for a while before it deploys, instead of appearing at once when its guns are paid.
- Army upkeep: each division should cost industry (or guns) per day to maintain, so a bigger army isn't free.
- Rename the crate, binary and repo from `hoi6-browser` / `hoi6_browser` to `salient` (Cargo.toml, imports, web/ wasm file name, run.sh).
- Exploit: fill the stockpile to max, then set deploy strength to the minimum: cheap low-strength divisions come out fast and the stockpile refills them right away, so you can spam divisions.
- Scheduled wars: a scenario can say that country A and country B go to war on date C (e.g. historical wars on the 1936 map).
- Fog of war: hide what other countries have, including their army (divisions on the map, the army line in the country panel) and factories, beyond what you could plausibly know.
- Sounds and music.
- Playtest: have Claude play the game for a while and report any bugs it finds.
