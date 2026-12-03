# Phone page

`index.html` is the whole page: one file, no build, embedded in the agent with `include_str!`
and served at `/` on both listeners (plan task 11). It polls `/api/v1/fleet` from the agent that
served it every 15 s (not while the tab is in the background) and shows the traffic light, the
problems behind it and every machine. A game mode card with On/Off/Auto appears once the agent
serves `/api/v1/game-mode` (plan task 8); setting it works through the tailnet URL only.

The agent sends a Content-Security-Policy that allows only this page's own inline style and
script, by SHA-256, and requests to its own origin. After editing either block, run
`cargo test -p spyhop phone_page`: it fails with the new hashes to put in
`crates/spyhop/src/server/page.rs`. Values from the agent are inserted with `textContent` only.
