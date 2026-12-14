# Changelog

All notable changes to this project are documented in this file.

## [Unreleased]

### Changed

- Signal K REST calls that fail on a malformed response body (or a WASM serialization failure) now reject with a JS `Error`, like HTTP status failures already did, instead of a bare string — error handlers can rely on `err instanceof Error` / `err.message` for every failure.

### Fixed

- When the AIS stream went silent — AIS receiver or NMEA gateway unplugged while the Signal K server stayed up, or the connection down for a long outage — the last AIS targets stayed on the chart indefinitely as live, dead-reckoned vessels: the 10-minute stale cleanup only ran when a new Signal K message arrived. It now also runs every 10 s while no messages arrive, so targets disappear 10 minutes after their last report.
- Updating the route being navigated re-anchored navigation on the next waypoint from when the planner was opened: if the course advanced during the edit (arrival at a waypoint, or another chartplotter setting the next point), Update sent navigation back to the waypoint already reached, and a route activated elsewhere while it was being edited from the routes list was left restarted at its first point. Update now re-anchors on the point Signal K is navigating to when the edit is saved. If that save's re-activation may have restarted the route (it succeeded, timed out or lost its response) without the re-anchor completing, retrying Update still restores the point from before the re-activation; if the server refused the re-activation, the retry re-anchors on the course in effect at the retry.
- One malformed route or waypoint on the Signal K server — for example a feature with `null` geometry, a position with fewer than two coordinates, or a non-object entry written by another app or plugin — made the whole route or waypoint list fail to load, so every route or waypoint disappeared from the chart. Such entries are now skipped and the rest are shown.
- In follow mode, the chart could stop tracking the own vessel after a touch with one finger on the chart and another on a map control or side panel (e.g. the scale bar) when the chart finger lifted first: the guard that pauses following while a finger is on the chart never cleared, so the camera stayed put — with the follow button showing "paused" — until the chart was touched again. The guard now clears as soon as no finger that started on the chart remains.
- An own-vessel Signal K delta with a `null` or otherwise malformed update or value entry (or a non-array `updates`) delivered nothing to extension widgets and threw out of the Signal K worker message handler, even for its well-formed values. Widgets now receive every well-formed value of such a delta: the delta is parsed once in the WASM core, which skips only the malformed entries, and the widget relay no longer re-parses it.
- Renaming a waypoint moved it: the waypoint popup took the position from the rendered map feature, which MapLibre snaps to its tile grid (about 13 m at zoom 6, up to ~150 m at zoom 4), and Rename sent that snapped position back to the server. "Navigate here", "Start route from here" and the shown coordinates used the same shifted point. The popup now uses the waypoint's stored server position.
- After switching Signal K servers, the previous server's chart catalogue stayed loaded while the new server's chart fetch failed, and its relative tile and style paths were then requested from the new server — the selected charts went blank or showed the wrong tiles with no error on the map. Its resolved WMTS layers were also kept, so a same-id WMTS chart on the new server reused the old server's tile URL, and a slow chart response from the old server could overwrite the new server's catalogue. A server switch now drops the old catalogue and WMTS resolutions immediately and only the latest load is applied; a failed reload of the same server still keeps the last good catalogue. The map also removes any tile chart layer whose chart is no longer in the catalogue, so the old server's chart stops drawing and fetching tiles instead of staying on the map with no picker card left to turn it off.
- Updating the route being navigated closed the planner before re-activating it and re-anchoring the next waypoint, so when either request failed or timed out the crew got no sign that navigation still followed the pre-edit route — and the error then appeared in the next, unrelated planner session. The planner now stays open until navigation is re-anchored (showing "Route saved — re-anchoring navigation…", with Discard withheld because the edit is already saved), shows the failure with Update usable to retry, and Discard clears the error. A save's late outcome only ever applies to the planner session that saved it, and edits made while it was pending keep the planner open instead of being dropped.
- Discarding an edit of the route being navigated while its update was still pending did not stop the update: when it reached the server late, navigation was still re-activated on the edited route and re-anchored, but a failure or timeout there was only logged to the console — with the planner already closed, the crew got no sign that navigation still followed the pre-edit route or the wrong next waypoint. Such a failure now shows as a "Re-activate edited route failed" alert on the map until dismissed; it neither hides nor clears the outcome of course commands given from the map after the Discard.
- An edit of the route being navigated that was discarded while its update was still pending, then reached the server late, re-activated the edited route and re-anchored its next waypoint even after the crew had since stopped navigation, activated another route or set "Navigate here" from the map — silently replacing that newer course with the abandoned route. A course command given after the save started that takes effect now takes precedence: the late update still saves the edited geometry, but navigation is left as the crew set it. A course command that fails changes nothing, so the re-anchor still runs; one still pending is waited for before each re-anchor step. If a course command succeeds while a re-anchor request is in flight, the server may have kept either one, so the re-anchor stops and a "Re-activate edited route failed … check the active course" alert is shown.
- Selecting a style-based chart (MapLibre style JSON) while its style server accepted the request but never answered — a wedged Signal K server, a stalled proxy, a link that dropped mid-response — kept the previous chart on the map indefinitely with no error, and re-selecting the chart never retried until the page was reloaded. The style request now times out after 30 s and enters the existing retry backoff, so the chart applies once the server answers again.
- AIS vessel details from the Signal K REST API (name, ship type, nav state, dimensions) were fetched only once at startup: the 3-minute refresh timer was cleared right after the app mounted and never restarted, so vessels first heard later in the session stayed unnamed and without those details. The refresh now keeps running, and it restarts when you switch servers.
- Tapping an AIS target, the own vessel or a MOB/SART icon did nothing since the deck.gl 9.4 upgrade — no info popup, no CPA label, no "Select item" picker for overlapping vessels: deck.gl 9.4 stopped providing the picking attribute the custom vessel layers read, so no vessel was ever hit. Vessel layers now derive their picking colour from the instance index, and taps select vessels again.
- After switching Signal K servers, the previous server's routes and waypoints stayed on the chart — still offering Edit, Delete, Activate and "Set as next waypoint" against the new server — for as long as the new server's resource fetch kept failing (server down, no v2 resources provider, restarting). A server switch now drops the old lists immediately; a failed reload of the same server still keeps the last good list.
- Saving or updating a route in the planner against a Signal K server that accepted the connection but never answered (half-up host, dropped Wi-Fi, black-holed route) left the Save button on "…" and disabled indefinitely with no error, so the only way out was Discard — losing the planned route. Route save/update, the route-list reload and the active-route re-activation that follow it now time out after 15 s into the planner's error message, with Save usable again and the planned route kept.
- The server-computed CPA for AIS targets (`navigation.closestApproach`, e.g. from signalk-derived-data) never reached the app from a real Signal K server, so the SK CPA ghost dots and the "SK: x nm" label never appeared: the AIS (`vessels.*`) subscription did not request that path. It is now subscribed.
- When the own vessel's `navigation.datetime` (from its GPS / NMEA 2000 system time) was more than 10 minutes behind the device clock — an unsynced tablet clock, a stalled time source, replayed data — every AIS update deleted the own vessel's state, so COG, SOG, heading and the active course flickered to empty about once a second (the route being cleared and re-fetched, and heading-/course-up rotation falling back). The stale-target cleanup now never removes the own vessel.
- After switching to another Signal K server that announces the same own-vessel id (e.g. two servers on one boat both configured with its MMSI, or a server whose hello names no vessel), the previous server's own ship — position, COG/SOG/heading and active route — reappeared as live data the moment the new server connected, even if it never reported an own position. Own-ship data is now shown only once the new server reports it.
- The track of a highlighted or popup AIS vessel was a one-time snapshot: it ended where the vessel was when clicked, falling further behind the moving icon for as long as the selection stayed open, and a vessel without server history never got a drawn track. The track now ends at the vessel's position when the history arrives and keeps extending to the live position (every 5 s, as in all-tracks mode); without server history it grows from live positions.
- The AIS vessel detail popup showed a snapshot from the moment it was opened while its "Updated … (N ago)" counter kept running, so a target that kept reporting looked minutes old, with tap-time SOG/COG/heading/ROT/position, anchored where the vessel was at tap time. The open popup now refreshes its data, age and anchor from every AIS update, like the vessel icon and CPA label.
- On the globe, the own-vessel COG line of a vessel just below 85° N/S was cut at 85° (the Mercator display limit, which the globe does not have), shrinking to almost nothing and snapping back to full length once the vessel crossed 85°. On the globe it now runs its full length and only stops at the pole; Mercator keeps the 85° cut.
- Vessel track history from a Signal K History API provider (e.g. signalk-to-influxdb2) was silently empty: position cells in the spec's GeoJSON `[longitude, latitude]` pair form were dropped, because only the `{longitude, latitude}` object form was read. Both forms are now accepted, restoring own-vessel and AIS track history from `/signalk/v2/api/history/values`.
- The own-vessel track ignored the track-history setting for its @signalk/tracks source: `/signalk/v1/api/tracks` was requested without a time window, so the plugin answered its own default — the last 24 h on current versions (more than a shorter setting), and on @signalk/tracks 3.0.x, which had no default window, the whole recording of every vessel in range on every load. The request now carries the setting as `duration=<minutes>m`, to the minute, so sub-hour settings get their own window rather than none. It is capped at 24 h: this all-vessel request is read only for the own vessel, whose longer history comes from `/self/track`.
- Removing an extension widget kept its saved per-widget settings in browser storage forever (a new widget always gets a fresh id, so they were never read again), slowly filling the storage the app shares with its settings, layout and chart caches. Removing a widget now deletes its saved state.
- A Man Overboard raise against a Signal K server that accepted the connection but never answered (half-up host, dropped Wi-Fi, black-holed route) stayed pending indefinitely with nothing on screen, which looked the same as a successful raise. The MOB button now shows a "Raising MOB alarm… not confirmed yet" status while the request is in flight, and the raise times out after 10 s into the "MOB alarm NOT raised" alert. With several taps in flight, only the latest tap's outcome is shown, so a slow earlier failure can no longer replace a later success.
- When browser storage was full or unavailable (quota exceeded, storage disabled), the chart picker could not be closed: recording the active charts as recently used threw before the sheet was dismissed, so the selection applied but the picker stayed open. The recently-used order now stays in memory when it cannot be saved, like the other stores.
- With browser location on, the own-vessel heading from the device compass ignored the screen rotation, so on a tablet or phone in landscape the boat icon, heading line and heading-up chart rotation were off by 90° (180° upside down). The compass heading now follows `screen.orientation.angle`, i.e. the direction the top of the screen points.
- A Signal K chart resource without `format`, `name` or `identifier` (all optional in Signal K's chart schema — typical for mapstyleJSON/TileJSON/WMS sources, or an MBTiles file without a `format` key) made the whole chart catalogue fail to load, leaving no charts at all. Such entries now load: a missing identifier falls back to the resource id, a missing name to the identifier, and WMS/WMTS without a format request PNG.
- A Signal K `navigation.datetime` value with a non-ASCII character in its fractional seconds could panic the WASM core (byte slice inside a multi-byte character); such timestamps are now rejected as unparseable.
- After any reconnect (server dropped the stream, returning to the tab while offline, or switching servers), AIS targets stopped arriving for the rest of the session: the subscribe messages were written to the old, closed WebSocket instead of the new one. They are now sent on the socket that just opened.
- When the last AIS targets went stale, or after switching to a Signal K server with no AIS targets, the previous targets stayed on the chart (dead-reckoning onward) indefinitely: an empty target set was never sent to the map. It is now, and the chart clears.
- A WMTS chart layer that is not published in a Web Mercator tile matrix set was requested on the service's other (Web Mercator) grid anyway, giving offset or missing tiles with no error. Such a layer is now shown in the picker as an unselectable "no Web Mercator tiles" card instead of one that draws a different layer of the chart; a chart whose `layers` hint names such a layer opens on the service's first Web Mercator layer instead, and only a service with no Web Mercator layer at all is reported as "Failed to load".
- Removing an extension widget, closing an extension panel, or an extension stopping one of its Signal K subscriptions dropped the whole Signal K connection (own vessel and AIS) until the reconnect a few seconds later: the app sent a per-path unsubscribe, which Signal K servers reject by closing the stream. Released paths are no longer unsubscribed upstream; the relay ignores them until the next reconnect.
- A WMTS chart whose URL is a pasted GetCapabilities link (`…?SERVICE=WMTS&REQUEST=GetCapabilities`) and whose service has no REST tile template showed no tiles on GeoServer/MapProxy: every tile request still carried `REQUEST=GetCapabilities` ahead of `REQUEST=GetTile`, so the server returned the capabilities XML. The `SERVICE`/`REQUEST`/`VERSION` params are now stripped before the GetTile URL is built; other query params (e.g. API keys) are kept.
- Route names, waypoint names and AIS vessel strings (name, MMSI, callsigns, skipper, type, status, flag, port) were inserted into map popups as raw HTML, so a route or waypoint named e.g. `<img src=x onerror=…>` ran script when tapped — script that could read the stored Signal K token. They are now escaped and always shown as plain text.
- Pasting a Signal K URL on its scheme's default port into the host field (e.g. `https://boat.example.com` or `https://boat.example.com:443`) switched to `wss` but kept the old port field value (e.g. 3000), so the app connected to `wss://boat.example.com:3000` and failed. Such URLs now use port 443 (`https`/`wss`) or 80 (`http`/`ws`).
- After switching to a Signal K server that reports no own position (GPS not fixed yet, shore/planning server), the previous server's own ship — position, COG/SOG/heading and active route — stayed on the chart as live data, was used for CPA against the new server's AIS targets, and was appended to the new server's track. The own-ship state and route are now cleared on a server switch; the chosen chart rotation (COG-, heading- or course-up) is kept across that gap rather than falling back to north-up.
- A widget extension that saved its own instance state with `state.set` was sent two identical `state.changed` events for the one write (one from the call itself, one echoed by the listener meant for writes from its config panel), so it re-read its state and reconfigured twice. It now gets exactly one; config-panel writes still reach the widget once.
- Routes followed in reverse were handled as if followed forward: the next-waypoint highlight, "Set as next waypoint", and the anchor used when editing the active route all pointed at the mirrored waypoint, and saving an edit to the active route switched navigation back to forward. Signal K's direction-relative point index is now mapped onto the route geometry, and re-activation keeps the travel direction.
- With the chart panned across the antimeridian, "Navigate here", "Add waypoint here", moving a waypoint, and route-planner points placed on the far side of the dateline were sent to Signal K with a longitude outside ±180° (e.g. `180.5`), which the server rejects or stores as an invalid position. Longitudes are now normalized to −180…180° before they are sent.
- "Add waypoint here" on the far side of the antimeridian suggested (and, with the name field cleared, saved) a default name built from the unwrapped map longitude, e.g. `180° 30.000' E`, while the waypoint itself was stored at 179° 30' W; west of −180° the name showed an impossible value such as `180° 30.000' W`. The suggested name and the "Navigate here" popup position now use the same normalized longitude that is sent to Signal K.
- Above 85° N/S, the own vessel's COG line (and the heading line in Mercator) collapsed to a single point, i.e. disappeared, whenever the course had any poleward component, with a jump back to full length at due east/west. Such a line is now drawn at its full length and only stops if it would reach the pole; lines starting below 85° are still cut at 85° as before.
- A WMTS chart that had a manual tile URL saved before the chart picker overhaul kept using that URL forever: the stored override took precedence over the picked layer and the server's capabilities, and the overhaul had removed the only controls to change or clear it. Stored manual URLs are now ignored, so such a chart resolves its capabilities and follows the layer picked in the chart picker.
- With "all AIS tracks" on, each vessel's track was fetched once and then frozen: it ended where the vessel was at fetch time and fell further behind the moving icon, and a vessel the server had no history for (or whose fetch failed) got no track for the rest of the session. Tracks are now extended to each vessel's live position every few seconds, refetched from the server every 5 minutes, failed fetches are retried after 30 s, and a vessel without server history gets a track grown from its live positions.
- An extension widget that subscribed to a Signal K path while the connection was coming up (at startup, after a reconnect, or after switching servers) could get every value for that path twice until the next reconnect: the subscribe already reached the newly opened socket, and the app sent it again when it handled the connection's open. Paths taken before the open is handled are now sent once, on open.
- An active route served as a GeoJSON FeatureCollection with a member whose `geometry` is `null` (valid GeoJSON) failed to load: the LineString search threw a `TypeError`, which was shown as the route error. Such members are now skipped.

## [0.22.0] - 2026-08-08

### Added

- App boot now waits for the WASM core to finish loading before mounting: a splash screen shows while it loads, and a fatal-error message (instead of a silent blank screen) if WASM init itself fails.
- Route popup now shows the route's total length.
- A route is highlighted on the chart while its popup is open (color configurable in Settings → Routes).

### Fixed

- A mount failure right after boot could write the error message into an already-removed boot-status element, leaving a blank screen; the boot splash also now announces loading/error state to assistive tech via aria-live.
- Pressing Enter in the route name field now saves the route, not just clicking Save.
- Saving or deleting a route/waypoint could be silently overwritten moments later by a slower, stale background reload response — the newest response now always wins.
- Route legs between near-antipodal waypoints could produce NaN/broken coordinates; they now fall back to the endpoint, like the existing degenerate-input cases.

## [0.21.0] - 2026-08-02

### Added

- Split view: two independent chart panes. Drag the divider handle in from the right/bottom screen edge to open the second pane (it starts as a clone of the first); push it back to either screen edge to close. New rulers spawn in the bigger pane when the view is split.

### Fixed

- The pinned vessel could end up outside the viewport after a drastic resize (window resize, orientation flip, split divider drag) — the pin is now re-anchored on every map resize.
- Map pitch (tilt) is now saved and restored across reloads, like center/zoom/bearing.
- Chart-picker thumbnails for charts crossing the antimeridian pointed at the wrong side of the planet; bounds containment and center now go through the WASM geo core.
- Vessels rendered hollow (outline only) under globe projection: deck.gl ≥9.3.3 enables backface culling for the whole globe view by default, and the custom vessel layers' fill triangles were wound clockwise. All vessel geometry is now normalized to counter-clockwise winding (pinned by a unit test across every geometry and morph blend), so globe culling works as designed and replaces the layers' in-shader far-hemisphere discard.
- Ruler and route-planner labels were invisible under globe projection — deck.gl's own text billboard quads fall to the same globe backface-culling default; the label layers now opt out of culling per layer (the overlay-wide opt-out stopped working in deck.gl 9.3.3).
- Ambiguous taps on overlapping routes now open the disambiguation menu instead of picking one arbitrarily.
- The compass button's long-press is cancelled when the finger slides off the button (touch pointer capture kept the leave event from firing).
- Two-finger gestures while following a vessel now match MapLibre's behavior when not following: pitch is exclusive with rotate/zoom, which is steadier in a shaky environment.
- Toggling the rotation mode no longer resumes a mode whose sensor (heading/COG) has become unavailable in the meantime.
- Ruler snap targets on dead-reckoned AIS vessels are now bounded by the same staleness cap as the CPA ring and dead-reckoning anchor — a vessel whose data went stale can no longer drag a snap target far from its last known position.
- Two quick chart switches could race: the slower, already-superseded style load could overwrite the newly selected chart. Each switch now supersedes any in-flight load.
- A fast-failing base-chart load (bad URL, CORS, DNS) was refetched in a tight loop; retries are now paced at 5 s and cancelled by a newer chart switch.
- Corrupt persisted layer-visibility entries (non-boolean values) are ignored and fall back to defaults instead of leaking strings into runtime flags.
- Closing the chart picker before the chart catalog had loaded (or after a chart vanished server-side) recorded a selected WMTS chart's recency under the wrong key, so its real entry silently aged out of the recently-used chart ordering.
- Dropping the follow pin (vessel leaving the viewport) could race the wheel-zoom and two-finger gesture handlers and throw a TypeError mid-gesture while following.
- An extension calling `map.getView` before the map finished mounting crashed the extension host; it now degrades to an empty view.

### Removed

- The "Show track" toggle in Settings → Own vessel; the same toggle lives in the chart picker's layer chips.
- The fullscreen toolbar button and its Fullscreen API integration — the installed PWA already launches fullscreen; in a browser tab the browser's own fullscreen (F11) still works.
- Plotter extensions can no longer move the map: `map.flyTo` and `map.fitBounds` in the extension host API are ignored (with a console warning). `map.getView` still works.
- The on-screen zoom slider.

## [0.20.1] - 2026-07-30

### Fixed

- AIS vessels now show their selection ring at the dead-reckoned position when tapped there.
- AIS hitbox enlarged for easier tapping.
- Tapping a crowded area now shows a disambiguation menu that includes own vessel and waypoints.
- Route and AIS track antimeridian handling overhauled

## [0.20.0] - 2026-07-28

### Added

- Active route can now be edited while navigating.

### Fixed

- CPA calculations correct for vessels near the antimeridian.
- CPA approach/opening direction classified by initial range rate instead of the first sample, improving accuracy.
- CPA label popup no longer left stranded when CPA computation is bailed out.
- (browser-gps): CPA readout bounded to a 5 s staleness limit via an own-state refresh tick.
- Cleared Signal K CPA values now properly clear the UI.
- AIS target disambiguation keyed by stable vessel ID to prevent misidentification.
- Fresh installs default to a single base layer; migrated settings clamped to remove conflicts.
- Chart-picker previews unmount when scrolled out of view, preventing WebGL context exhaustion.
- Compass long-press timer cancelled when the pointer leaves the button.
- Widget arrange-mode idle timer released on component destroy.

## [0.19.1] - 2026-07-18

### Fixed

- Widget arrange mode no longer exits while a drag is still in progress.

## [0.19.0] - 2026-07-18

### Added

- Two-tap AIS information panel showing closest point of approach (CPA) to other vessels.
- Widgets are clickable and freely resizable.
- Chart picker closes automatically when a chart is selected.

## [0.18.1] - 2026-07-15

### Added

- Chart picker closes when clicking anywhere on the main map.
- Chart previews load lazily — faster initial chart picker open.
- Compass button visual polish.

## [0.18.0] - 2026-07-13

### Added

- Chart picker completely redesigned as a bottom pane with live previews; only one chart active at a time.
- Layer visibility controls moved into the chart/layer menu.
- Watercolor base map option.
- Charts sorted by most recently used.
- PWA launches in fullscreen mode.

### Changed

- Measurements and route drawing now start from the context menu (long-press / right-click on the chart) instead of a dedicated toolbar button.
- Rotation control and compass merged into a single combined control, relocated to the bottom-left alongside the pin control.

### Fixed

- Touch-to-pan made reliable.
- Route-point deletion restored on mobile.
- All other interactions blocked while a measurement or route is being drawn.

## [0.17.1] - 2026-07-04

### Fixed

- Widget data delivery broken by the own-vessel filter introduced in 0.16.1.
- Correct zoom slider direction; add a visual drag hint.

## [0.17.0] - 2026-07-03

### Added

- Vertical zoom slider.
- Map scale switches to metres at close range.
- Ruler snaps to the own vessel first, then to the nearest AIS target.

### Changed

- Panning the chart while the vessel is locked now updates the pinned position instead of being blocked.

### Fixed

- AIS popup opens at the vessel's actual position, not the click point.
- AIS track now terminates at the vessel, not short of it.
- Ruler popup closes on mousedown, consistent with other popups.
- Pointer events no longer handled by two overlapping layers simultaneously.

## [0.16.1] - 2026-07-03

### Fixed

- Routing mode now turns off properly when navigation stops.
- Draw the hull shape for AIS vessels that report COG but not heading.
- Prevent "timelapse" jump after returning to a backgrounded tab.
- Don't discard already-received Signal K data on WebSocket reconnection.
- Enforce a single WebSocket connection; drop duplicate connections.
- Scroll the chart list when it exceeds the viewport height.

## [0.16.0] - 2026-06-30

### Added

- Activate specific waypoints of a route directly, instead of only the next one.
- Morph AIS vessels seamlessly between icon and rendered shape.

### Changed

- Move geo-math computations into Rust/WASM.
- Replace the third-party `signalk` crate with a purpose-built parser — fixes a dispatch bug where `.accuracy` sibling paths would silently overwrite `courseOverGroundTrue`.
- Move Signal K API v2 handling into Rust/WASM.

### Fixed

- Persist follow-vessel lock, map rotation mode and projection choice across page reloads.
- Don't draw double lines for vessel states on icons.
- Don't elongate day symbols on vessel shapes.
- Show even very slow vessels in dead-reckoning.
- Adapt the settings panel to the available screen size.

## [0.15.0] - 2026-06-25

### Added

- Start the map at the last viewed position, falling back to the vessel's position.

### Fixed

- Don't subscribe to every vessel and path over the Signal K WebSocket — only what's displayed.
- Draw the active route, bearing line and own-vessel markers on top of AIS vessels.
- Make widgets usable when served over plain HTTP (non-secure context).

## [0.14.1] - 2026-06-15

### Changed

- Join chart offset and pinned-position state into a single type for type safety.

### Fixed

- Guard `onZoomEnd` against infinite loops.
- Avoid a MapLibre bug that triggered infinite recursion on zoom.
- Stop globe mode, pinned position and wheel-scroll from jarring the vessel's on-screen location.
- Load newly added chart layers in the currently active projection.

## [0.14.0] - 2026-06-14

### Added

- Support for plotter-extensions.

## [0.13.0] - 2026-06-14

### Changed

- Move the projection toggle button into the charts pane.

### Fixed

- Drop an accidentally committed zoom-debug layer.
- Don't unlock the chart after a ruler interaction.

## [0.12.1] - 2026-06-14

### Added

- Restored browser-location support (reverts the removal shipped in 0.12.0 — it broke more setups than it fixed).

### Fixed

- Pitch and zoom around the vessel correctly when position is locked, on touch screens.
- No sticky `:hover` state left behind on touch devices.
- Tweak line annotation rendering.

## [0.12.0] - 2026-06-13

### Added

- Honor `signalk-chart`'s tile URL for vector charts.
- Lock follow-vessel position until explicitly unlocked.
- Lock chart rotation until explicitly unlocked.
- Indicator for when the charts pane is open.
- Layer visibility control.

### Changed

- Disable double-click-to-zoom (conflicted with chart interaction).
- Show available charts immediately, without waiting on a round trip.
- Style locked chart rotation consistently with locked vessel position.
- Drop the redundant own-track display toggle.
- Optimize the settings commit flow.
- Reduce data uploaded to the GPU when a layer isn't needed.

### Removed

- **Breaking:** dropped support for browser-supplied geolocation (reverted in 0.12.1).

### Fixed

- Stop flickering on data reload.
- Draw dead-reckoning lines for exactly as long as the predictor horizon.
- Catch transient chart-loading errors instead of failing hard.
- Honor the fixed vessel position when rotating or pitching the map manually.
- Show at most one popup at a time.
- Fix own-track API requests.

## [0.11.4] - 2026-06-03

### Changed

- Nicer default colors.

### Fixed

- Incorrect license metadata published to npm.
- Render at full frame rate while actively interacting with the map.

## [0.11.3] - 2026-06-03

### Added

- Show Signal K connection status in the settings cogwheel.

### Changed

- Guard ruler snap-point calculation behind a cheaper pre-check.

### Fixed

- Force Firefox to keep delivering high-precision location updates continuously.

## [0.11.2] - 2026-06-02

### Fixed

- Don't change camera perspective when entering or leaving tracking view.
- Fix route segment text color.
- Hide the built-in MapLibre button.
- Show the route-editing HUD immediately instead of after a delay.

## [0.11.1] - 2026-06-02

### Fixed

- Correct Signal K auth scheme handling.

## [0.11.0] - 2026-06-01

### Added

- Show all routes on the chart, not just the active one.
- Login flow.
- "Navigate Here" button.
- Route stop action from the route popup.
- Button to activate a route.
- Route planner, including editing existing routes and route deletion.
- Waypoints support.
- Man Overboard (MOB) button with a custom swimmer icon and confirmation flow.
- "Follow Vessel" mode that locks the vessel into place.

### Changed

- Use `easeTo` instead of `jumpTo` for heading-based chart rotation, and smooth deceleration once compass heading stabilizes.
- Only show populated fields in the AIS popup.
- Consolidate the map toolbar into a single flex column; reorder buttons.
- Clean up click-handling logic.

### Fixed

- Really limit AIS animation to the configured frame rate.
- Draw the own vessel on top of AIS targets.
- Stabilize and center the rotation-mode button.
- MOB notifications: use the v1 REST API (v2 has no notifications endpoint), correct request body shape, and don't cancel on a second press.
- Remove an invalid `uniform` keyword inside the `layerUniforms` UBO that broke some GPUs.
- Redraw on COG (course-over-ground) change.
- Fix the vessel track API integration.

## [0.10.0] - 2026-05-31

### Added

- Own-vessel track recording and display.
- AIS target track fetching.
- BRG (bearing-up) chart rotation mode.
- "Keep screen on" option.
- Request a higher-quality GPS fix from the browser.

### Changed

- Ignore the active route's course when using the browser's own GPS.

### Fixed

- Draw routes crossing the antimeridian correctly, using great-circle segments.
- Improve browser-GPS performance by avoiding unnecessary updates; use `jumpTo` instead of `easeTo` for compass updates.

## [0.9.0] - 2026-05-30

### Added

- More advanced color picker.
- Borders for vessel polygons.
- Deep links into specific settings panels.

### Fixed

- Performance of browser-GPS-driven updates.

## [0.8.0] - 2026-05-29

### Changed

- Coalesce browser position updates for better performance.

## [0.7.0] - 2026-05-29

### Added

- Show the vessel's current route on the chart.
- Use compass heading from the browser as a fallback source.
- "About" section.

### Changed

- Delete a ruler via its popup instead of a small X control.
- Reorganize the settings panel.

## [0.6.0] - 2026-05-29

### Added

- Browser GPS toggle in settings.
- Show map scale in nautical miles.

### Fixed

- AIS icon no longer cross-fades when no hull polygon is drawn.
- MVT/S57 chart loading no longer fails permanently when the first style fetch fails.

## [0.5.0] - 2026-05-29

### Added

- North indicator compass shown whenever the map isn't North-up.

### Changed

- Narrow the AIS arrow icon; cap the dead-reckoning predictor to one full circle.

### Fixed

- Guard `style.load` handlers and set an explicit text font for AIS labels.
- Remap unsupported glyph fonts; force a service-worker update on deploy.
- Move the north indicator below the zoom controls.
- Disable MapLibre's `bearingSnap` (set to 0) so small heading changes aren't suppressed.

## [0.4.0] - 2026-05-28

### Added

- Auto-reconnect the Signal K WebSocket on disconnect or when the app returns from background.
- Support for S57/MVT vector charts.

### Changed

- Raise `maxPitch` to 85° for a flatter 3D view.

### Fixed

- Apply the vessel name from the REST API into the AIS "cold" map.
- Handle `{-y}` (TMS) tile URL schemes.
- Set the browser tab title to "Winga Chart Plotter".
- Make PWA manifest paths relative for subpath deployments.

## [0.3.0] - 2026-05-28

### Added

- Callsign, port, flag and air-height fields in vessel info.
- HF callsign and skipper name in vessel info.
- Navigational status in the AIS vessel-info popup.
- Live-updating age counter in the AIS popup.
- FPS configuration option.
- AIS decorations.
- Disambiguation popup when clicking overlapping AIS targets.
- Adaptive AIS icon border color.

### Fixed

- Apply the vessel name from the REST API into the AIS cold map.
- Reverted the signalk-aisstream ROT-plugin compensation workaround — it caused more problems than it solved.

## [0.2.1] - 2026-05-28

### Fixed

- Don't call `easeTo` during user interactions.
- Remove the built-in MapLibre compass button (superseded by the custom rotation-mode control).

## [0.2.0] - 2026-05-27

### Added

- Map rotation modes: North-up, COG, heading, bearing and manual, with a toggle button.

## [0.1.7] - 2026-05-27

### Changed

- Add `repository` field to `package.json` (npm packaging metadata).

## [0.1.6] - 2026-05-27

### Changed

- Isolate `maplibre-gl` into its own build chunk for better caching and load performance.

## [0.1.5] - 2026-05-27

### Changed

- Use `logo_with_border.png` for all app icons.

### Fixed

- Use a relative base path for Signal K webapp subpath mounting, restricted to production builds.
- Don't pass a `[1,0]` line-dasharray for solid lines.
- Add a character set to ruler `TextLayer`s so °, · and ✕ render correctly.

## [0.1.0] - 2026-05-26

Initial public groundwork: the first end-to-end pipeline from Signal K through the Rust/WASM core to a MapLibre-rendered chart with AIS overlays.

### Added

- First full data pipeline: Signal K connection and state handling moved into Rust/WASM.
- Configurable Signal K server connection, with error display.
- Heading, rhumb-line and great-circle line rendering.
- Switchable map projections.
- Support for the Signal K charts API, plus WMS/WMTS chart sources.
- AIS target rendering, including real-world vessel size, popups with extra vessel info, and timestamps.
- AIS cross-fade-free dead-reckoning animation.
- Links to external vessel-tracking platforms from the AIS popup.
- Adjustable AIS COG line length.
- "Fly to vessel" button; sticky follow-vessel mode; remembered chart layer selection.
- Fullscreen support and installable PWA (incl. offline app-shell service worker).
- Rulers for on-chart distance/bearing measurement.
- WebGL context-recovery handling.
- Signal K webapp packaging with automatic server URL detection.
- Zero-copy typed-array AIS data pipeline; AIS icons moved to the GPU.

### Changed

- AIS targets and overlays now render correctly in globe mode, including when zoomed out, rotated or tilted.
- Self-animating AIS layers, eliminating per-frame `setProps()` calls.
- Read zoom from the viewport during `draw()` instead of rebuilding layers on zoom change.
- Switched the deck.gl overlay to non-interleaved rendering mode for better performance; coalesced self-vessel position updates; throttled AIS label updates to 1Hz.

### Fixed

- Numerous early-stage fixes: vessel rendering across world copies, rhumb-line behavior near the poles, type-checking errors, premature `setProjection` calls, missing speed/heading updates, mobile map freezing, duplicate AIS popups, missing/incomplete AIS target data, ghost rendering for hull-less vessels, line-style handling, and Mercator-correct GPU point scaling.
