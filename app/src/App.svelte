<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import Map from './components/Map.svelte';
  import FaIcon from './lib/FaIcon.svelte';
  import {
    faGear, faRuler,
  } from '@fortawesome/free-solid-svg-icons';
  import { routePlanner } from './stores/routePlanner.svelte';
  import { reanchorPointIndex } from './stores/routeLogic';
  import { waypoints } from './stores/waypoints.svelte';
  import { saveRoute, updateRoute, raiseMob, activateRoute, setActiveRoutePointIndex, isStatusRejection } from './lib/wasmRest';
  import { gcDistanceNm, unionViewBounds } from './lib/wasmGeo';

  let plannerSaving = $state(false);
  let plannerDiscardConfirm = $state(false);
  let plannerError = $state<string | null>(null);
  /** An active-route edit is saved; its re-activation/re-anchor is still pending. */
  let plannerReanchoring = $state(false);

  let canSaveRoute = $derived(!plannerSaving && routePlanner.name.trim() !== '' && routePlanner.waypoints.length >= 2);

  function closePlanner() {
    routePlanner.exit();
    plannerError = null;
    plannerDiscardConfirm = false;
  }

  function handleDiscard() {
    if (routePlanner.name.trim()) {
      plannerDiscardConfirm = true;
    } else {
      closePlanner();
    }
  }

  async function handleSaveRoute() {
    if (!canSaveRoute) return;
    plannerSaving = true;
    plannerError = null;
    // Capture before any async call — state is cleared by routePlanner.exit(),
    // and the planner stays editable (or is replaced) while the save is pending.
    const session               = routePlanner.session;
    const editingUuid           = routePlanner.editingRouteUuid;
    const wasEditingActiveRoute = editingUuid !== null && editingUuid === route.activeUuid;
    // Re-anchor on the point Signal K is navigating to now — the course may
    // have advanced, or the route been activated elsewhere, since the planner
    // opened — unless an earlier Update of this session re-activated the route
    // (restarting it at point 0) short of its re-anchor: restore that one's point.
    const nextPoint             = route.nextPoint;
    const pinnedAnchor          = routePlanner.anchorPoint;
    const anchorPoint           = !wasEditingActiveRoute ? null
      : pinnedAnchor ?? (nextPoint ? { lon: nextPoint.longitude, lat: nextPoint.latitude } : null);
    const reverse               = wasEditingActiveRoute && route.reverse;
    const sentName              = routePlanner.name.trim();
    const sentWaypoints         = routePlanner.waypoints.map(({ lon, lat }) => ({ lon, lat }));
    // A course command the crew issues after this point (from a map popup,
    // e.g. after Discard) that takes effect supersedes the re-anchor.
    const courseMark            = commandFailures.mark();
    try {
      if (editingUuid) {
        await updateRoute(settings.signalkHttpUrl, editingUuid, sentName, sentWaypoints, auth.authHeaders);
      } else {
        await saveRoute(settings.signalkHttpUrl, sentName, sentWaypoints, auth.authHeaders);
      }
      // Editing the active route keeps the planner open until navigation is
      // re-anchored, so a failed re-activation shows in its error and Update
      // retries it (idempotent PUTs). A new route exits at once: a retried
      // POST would duplicate it.
      if (!wasEditingActiveRoute && routePlanner.session === session) closePlanner();
      // The active-route edit is on the server now: nothing is left to
      // discard, and leaving before the re-anchor settles would hide its failure.
      if (wasEditingActiveRoute && routePlanner.session === session) {
        plannerReanchoring = true;
        plannerDiscardConfirm = false;
      }
      await routes.load(settings.signalkHttpUrl);
      // Re-anchor navigation to the closest waypoint in the updated route.
      if (wasEditingActiveRoute && editingUuid) {
        // One re-anchor request, skipped once a crew course command took
        // effect. It first waits for the crew's pending course commands: one
        // that succeeded is the newer intent — re-activating or moving the
        // point index would silently override it. A failed one changed
        // nothing, so the course in effect still needs the re-anchor
        // (re-activation alone restarts the route at pointIndex 0). A crew
        // command that succeeds while the request is in flight leaves the
        // outcome unknown — Signal K commits a route activation or point
        // index only after reading the route, so either may have won: stop
        // and tell the crew rather than guess.
        const reanchorStep = async (send: () => Promise<void>): Promise<void> => {
          await commandFailures.settled('course');
          if (commandFailures.succeededSince('course', courseMark)) return;
          const sentMark = commandFailures.mark();
          await send();
          await commandFailures.settled('course');
          if (commandFailures.succeededSince('course', sentMark)) {
            throw new Error('a course command was given while navigation was being re-anchored to the edited route; the server may have kept either — check the active course');
          }
        };
        const reanchor = (async () => {
          try {
            await reanchorStep(async () => {
              // Once sent, the route may restart at point 0: a retrying Update
              // must re-anchor on this save's point, not the live course.
              if (routePlanner.session === session) routePlanner.anchorPoint = anchorPoint;
              try {
                await activateRoute(settings.signalkHttpUrl, editingUuid, reverse, auth.authHeaders);
              } catch (e) {
                // Refused by the server: the course is as it was before this
                // save, and so is the pin. A timeout or lost response may have
                // restarted the route: keep this save's pin.
                if (isStatusRejection(e) && routePlanner.session === session) routePlanner.anchorPoint = pinnedAnchor;
                throw e;
              }
            });
          } finally {
            // The update is on the server whatever the re-activation's outcome,
            // and the route may still be active. Same href → route.update()
            // won't refetch; the cached geometry is pre-edit.
            route.refreshGeometry(settings.signalkHttpUrl);
          }
          const pointIndex = anchorPoint ? reanchorPointIndex(sentWaypoints, anchorPoint, reverse, gcDistanceNm) : null;
          if (pointIndex !== null) {
            await reanchorStep(() => setActiveRoutePointIndex(settings.signalkHttpUrl, pointIndex, auth.authHeaders));
          }
          if (routePlanner.session === session) routePlanner.anchorPoint = null;
        })();
        // Discarded before the update committed: the edit is live anyway, but
        // no planner is left to show a failed re-anchor — alert app-wide.
        // Still hold Save until it settles: a newer session re-anchoring
        // concurrently could get this chain's stale point index sent last.
        // No 'course' target: its intent predates the Discard, so it must not
        // supersede (hide or clear) course commands the crew issued since.
        if (routePlanner.session !== session) {
          runCommand('Re-activate edited route', null, reanchor);
          await Promise.allSettled([reanchor]);
          return;
        }
        await reanchor;
        // Done: close the planner, unless it now holds another session or
        // edits made while this save was pending (not on the server yet).
        const unchanged = routePlanner.name.trim() === sentName
          && routePlanner.waypoints.length === sentWaypoints.length
          && routePlanner.waypoints.every((w, i) => w.lon === sentWaypoints[i]!.lon && w.lat === sentWaypoints[i]!.lat);
        if (routePlanner.session === session && unchanged) closePlanner();
      }
    } catch (e) {
      console.error('[planner] Failed to save route:', e);
      // Only into the session that saved: once it is closed the HUD is gone
      // and the error would surface in the next, unrelated session.
      if (routePlanner.session === session) plannerError = String(e);
    } finally {
      plannerSaving = false;
      plannerReanchoring = false;
    }
  }
  import Settings from './components/Settings.svelte';
  import ChartPicker from './components/ChartPicker.svelte';
  import WidgetPanel from './components/WidgetPanel.svelte';
  import WidgetPlaceholder from './components/WidgetPlaceholder.svelte';
  import ExtPanel from './components/ExtPanel.svelte';
  import { vessel, fixFromSk } from './stores/vessel.svelte';
  import { settings, SPLIT_RATIO_MIN, SPLIT_RATIO_MAX, type SettingsTab } from './stores/settings.svelte';
  import { panes, setPaneLayout, visiblePanesFor, type PaneState } from './stores/pane.svelte';
  import { startRulerSnapSync } from './lib/rulerSnap';
  import { charts } from './stores/charts.svelte';
  import { ais } from './stores/ais.svelte';
  import { fetchVesselInfo } from './lib/wasmRest';
  import { pollVesselInfo } from './lib/vesselInfoPoller.svelte';
  import { acquireWakeLock, releaseWakeLock } from './lib/wakeLock';
  import { headingFromAlpha, headingFromWebkitCompass } from './lib/compassHeading';
  import { route } from './stores/route.svelte';
  import { track } from './stores/track.svelte';
  import { routes } from './stores/routes.svelte';
  import { auth } from './stores/auth.svelte';
  import { connection } from './stores/connection.svelte';
  import { commandFailures, runCommand } from './stores/commandFailures.svelte';
  import { plotterExtensions, type ButtonDef } from './stores/plotterExtensions.svelte';
  import { createSkRelay, type SkSelfValue } from './lib/sk-relay';
  import { type MapControl, type PanelControl } from './lib/plotterext-host';

  // Message types received from the SignalK worker.
  interface WsState {
    position?: { longitude: number; latitude: number };
    cog?: number; sog?: number; heading?: number;
    course?: { nextPoint?: { longitude: number; latitude: number }; previousPoint?: { longitude: number; latitude: number }; activeRoute?: { href: string; name?: string; pointIndex: number; reverse: boolean } };
  }
  interface AisColdData { id: string; name?: string; mmsi?: string; skCpa?: { distanceM: number; timeToS: number } | null; }
  type WorkerMsg =
    | { type: 'state';  state: WsState; serverGen: number }
    | { type: 'status'; status: number }
    | { type: 'ais';    hot: ArrayBuffer; ids: string[]; cold: AisColdData[] }
    | { type: 'delta';  values: SkSelfValue[] }
    | { type: 'error';  message: string };

  // Explicit interface matching Map.svelte's exported functions, so TypeScript
  // can fully verify the calls without `eslint-disable` suppression.
  interface MapInstance {
    getView(): { center: [number, number]; zoom: number; bounds: [number, number, number, number] };
    addRuler(): void;
    setProjection(proj: string): void;
    closePopup(): void;
  }

  let mapComp             = $state<MapInstance | null>(null);
  let mapComp1            = $state<MapInstance | null>(null);
  /** Pane the (single, app-level) chart picker is open for; null = closed. */
  // $state.raw: PaneState must keep its identity (compared against panes[i]);
  // a deep $state proxy would break === and re-proxy the pane's stores.
  let pickerFor           = $state.raw<PaneState | null>(null);
  let settingsComp        = $state<{ open(): void; openTo(t: SettingsTab): void } | null>(null);

  // ── Split divider drag ────────────────────────────────────────────────────
  // The divider doubles as the split-view control: outside the split it parks
  // at the collapsed pane's screen edge as a drawer handle — EITHER edge is a
  // resting position (paneLayout names the pane that stays fullscreen).
  // Grabbing the handle mounts the other pane and the divider follows the
  // pointer; the release either settles into the 20-80% band or collapses a
  // pane again. No Settings toggle needed.
  let panesEl: HTMLDivElement | undefined;
  /** Live ratio during a divider drag; null when idle or parked (persisted value applies). */
  let dragRatio = $state<number | null>(null);
  /** True from pointerdown to up/cancel — disables the settle transition so the divider tracks the pointer exactly. */
  let dividerDragging = $state(false);
  const splitRatio = $derived(dragRatio ?? settings.splitRatio);
  const splitOpen  = $derived(settings.paneLayout === 'split');
  const pane0Visible = $derived(visiblePanesFor(settings.paneLayout).includes(panes[0]));
  const pane1Visible = $derived(visiblePanesFor(settings.paneLayout).includes(panes[1]));
  /** Release threshold: let go with a pane under half its minimum size and that pane collapses. */
  const SPLIT_OPEN_THRESHOLD = SPLIT_RATIO_MIN / 2;
  // Divider orientation for screen readers — mirrors the CSS orientation media
  // query that lays out the panes: side-by-side panes (landscape) are split by
  // a vertical separator, stacked panes (portrait) by a horizontal one.
  const landscapeMql = window.matchMedia('(orientation: landscape)');
  let isLandscape = $state(landscapeMql.matches);

  /** Raw divider position as a pane-0 fraction — unclamped, so the parked zone is reachable. */
  function dividerFracFromEvent(e: PointerEvent): number {
    if (!panesEl) return settings.splitRatio;
    const r = panesEl.getBoundingClientRect();
    // Horizontal split axis in landscape, vertical in portrait — same
    // orientation source the pane layout CSS and aria-orientation use (the
    // aspect-ratio test would disagree with the media query at width == height).
    return isLandscape
      ? (e.clientX - r.left) / r.width
      : (e.clientY - r.top) / r.height;
  }
  function onDividerDown(e: PointerEvent): void {
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dividerDragging = true;
    // Opening gesture: mount the collapsed pane immediately so it follows the
    // pointer out of the edge from the first moment — that is what makes
    // the drawer discoverable.
    if (!splitOpen) setPaneLayout('split');
    onDividerMove(e);
  }
  function onDividerMove(e: PointerEvent): void {
    if (!dividerDragging) return;
    // Follow the pointer everywhere, including outside the 20-80% band —
    // the release below either bounces back into the band or collapses a pane.
    dragRatio = Math.min(1, Math.max(0, dividerFracFromEvent(e)));
  }
  function onDividerUp(): void {
    if (!dividerDragging) return;
    dividerDragging = false;
    if (dragRatio !== null) {
      // Released (almost) at an edge — that pane collapses and the divider
      // parks. The pre-drag ratio is deliberately not overwritten, so the
      // next open restores it.
      if (1 - dragRatio < SPLIT_OPEN_THRESHOLD)  setPaneLayout('solo0');
      else if (dragRatio < SPLIT_OPEN_THRESHOLD) setPaneLayout('solo1');
      else settings.setSplitRatio(dragRatio); // clamps → settles back into the band
    }
    dragRatio = null;
  }
  function onDividerKey(e: KeyboardEvent): void {
    const delta = (e.key === 'ArrowLeft' || e.key === 'ArrowUp') ? -0.05
                : (e.key === 'ArrowRight' || e.key === 'ArrowDown') ? 0.05 : 0;
    if (delta === 0) return;
    e.preventDefault();
    if (!splitOpen) {
      // Parked: a step inward (away from the parked edge) re-opens the split
      // at its last persisted ratio.
      if (settings.paneLayout === 'solo0' ? delta < 0 : delta > 0) setPaneLayout('split');
      return;
    }
    // Already at a clamp — one more step outward collapses that side's pane.
    if (delta > 0 && settings.splitRatio >= SPLIT_RATIO_MAX) { setPaneLayout('solo0'); return; }
    if (delta < 0 && settings.splitRatio <= SPLIT_RATIO_MIN) { setPaneLayout('solo1'); return; }
    settings.setSplitRatio(settings.splitRatio + delta); // store clamps
  }
  let worker: Worker | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let reconnectDelay = 2000; // ms, doubles on each failure up to 30s

  // Plotter-extensions relay and control objects
  const relay = createSkRelay((msg) => worker?.postMessage({ type: 'send', msg }));

  const mapControl: MapControl = {
    // Visible area across panes: in split view, the dateline-aware union of
    // both cameras (WASM — arcs on the circle, so two panes on either side of
    // the antimeridian merge across it instead of spanning the globe through
    // Greenwich). zoom is min(z0, z1): a scale bound ("no more zoomed-in than
    // the most zoomed-out pane"), NOT a fit — a fit zoom would need a target
    // viewport, and a cross-pane union has none.
    getView: () => {
      // Either pane can be the solo/fullscreen one — gather whatever is mounted.
      const v0 = pane0Visible ? mapComp?.getView() : null;
      const v1 = pane1Visible ? mapComp1?.getView() : null;
      // Extension asks before any pane's Map has mounted — degrade to the
      // same empty view Map.getView() itself returns when it has no map.
      if (!v0 && !v1) return { center: [0, 0] as [number, number], zoom: 0, bounds: [0, 0, 0, 0] as [number, number, number, number] };
      if (!v0 || !v1) return (v0 ?? v1)!;
      const u = unionViewBounds(v0.bounds, v1.bounds);
      return {
        center: u.center,
        zoom: Math.min(v0.zoom, v1.zoom),
        bounds: u.bounds,
      };
    },
    // Extensions may not steer the camera — navigation intent comes from the
    // user. Kept as warning no-ops so existing extensions keep working.
    flyTo:     () => { console.warn('[ext] map.flyTo ignored — extensions cannot move the map'); },
    fitBounds: () => { console.warn('[ext] map.fitBounds ignored — extensions cannot move the map'); },
  };

  const panelControl: PanelControl = {
    openPanel:        (extId, panelId) => { plotterExtensions.openPanelFor({ extensionId: extId, panelId, isConfig: false }); },
    togglePanel:      (extId, panelId) => { plotterExtensions.togglePanelFor(extId, panelId); },
    closePanel:       ()               => { plotterExtensions.closePanelFor(); },
    openConfigPanel:  (extId, instanceId, widgetId) => {
      const manifest = plotterExtensions.extensions.get(extId);
      const wDef = manifest?.widgets?.find(w => w.id === widgetId);
      if (wDef?.configPanel) {
        plotterExtensions.openPanelFor({ extensionId: extId, panelId: wDef.configPanel, isConfig: true, targetInstance: instanceId, targetWidget: widgetId });
      }
    },
    toggleConfigPanel: (extId, instanceId, widgetId) => {
      const manifest = plotterExtensions.extensions.get(extId);
      const wDef = manifest?.widgets?.find(w => w.id === widgetId);
      if (!wDef?.configPanel) return;
      const cur = plotterExtensions.openPanel;
      if (cur !== null && cur.extensionId === extId && cur.panelId === wDef.configPanel) {
        plotterExtensions.closePanelFor();
      } else {
        plotterExtensions.openPanelFor({ extensionId: extId, panelId: wDef.configPanel, isConfig: true, targetInstance: instanceId, targetWidget: widgetId });
      }
    },
  };

  // Latest compass heading from DeviceOrientation API, shared between the two effects below.
  let latestCompassHeadingRad: number | null = null;

  $effect(() => {
    if (!settings.useGeoLocation || !('geolocation' in navigator)) return;

    let watchId: number | null = null;
    let lastUpdateMs = Date.now();

    function startWatch(): void {
      lastUpdateMs = Date.now();
      watchId = navigator.geolocation.watchPosition(
        (pos) => {
          lastUpdateMs = Date.now();
          settings.setGeoError(null);
          const { longitude, latitude, speed, heading, accuracy } = pos.coords;
          settings.setGeoAccuracy(accuracy);
          vessel.set({
            position: { longitude, latitude },
            // Geolocation heading is in degrees true [0, 360), undefined when stationary.
            // Convert to radians, fall back to null so predictors are hidden when still.
            cog: heading !== null && isFinite(heading) ? heading * (Math.PI / 180) : null,
            sog: speed !== null && isFinite(speed) ? speed : null,
            // Include latest compass heading so the vessel icon rotates.
            heading: latestCompassHeadingRad,
          });
        },
        (err) => {
          console.warn('[geolocation] error', err.code, err.message);
          if (err.code === GeolocationPositionError.PERMISSION_DENIED) {
            settings.setGeoAccuracy(null);
            settings.setGeoError('Location access denied — check browser/OS permissions');
            settings.apply({ useGeoLocation: false });
          } else if (err.code === GeolocationPositionError.TIMEOUT) {
            // Firefox Android can silently stall after a timeout — restart the watch.
            console.warn('[geolocation] timeout, restarting watch');
            if (watchId !== null) { navigator.geolocation.clearWatch(watchId); watchId = null; }
            startWatch();
          } else {
            settings.setGeoAccuracy(null);
            settings.setGeoError(
              err.code === GeolocationPositionError.POSITION_UNAVAILABLE
                ? 'Location unavailable — GPS signal lost'
                : `Location error: ${err.message}`,
            );
          }
        },
        // timeout:Infinity avoids spurious TIMEOUT errors between GPS fixes;
        // the watchdog below handles real stalls.
        { enableHighAccuracy: true, maximumAge: 0, timeout: Infinity },
      );
    }

    startWatch();

    // Firefox Android sometimes silently stops the watch without any error callback.
    // Restart if no update has arrived within STALE_MS.
    const STALE_MS = 30_000;
    const watchdog = setInterval(() => {
      if (Date.now() - lastUpdateMs > STALE_MS) {
        console.warn('[geolocation] watchdog: no updates for 30 s, restarting watch');
        if (watchId !== null) { navigator.geolocation.clearWatch(watchId); watchId = null; }
        startWatch();
      }
    }, STALE_MS / 2);

    // The browser may suspend the watch when the page is hidden (screen off, tab switch).
    // Re-start as soon as the user returns.
    function onPageVisible(): void {
      if (document.visibilityState === 'visible') {
        if (watchId !== null) { navigator.geolocation.clearWatch(watchId); watchId = null; }
        startWatch();
      }
    }
    document.addEventListener('visibilitychange', onPageVisible);

    return () => {
      if (watchId !== null) navigator.geolocation.clearWatch(watchId);
      clearInterval(watchdog);
      document.removeEventListener('visibilitychange', onPageVisible);
      settings.setGeoAccuracy(null);
      latestCompassHeadingRad = null;
    };
  });

  // Subscribe to the device compass (DeviceOrientation API) when browser geo is active.
  // - Chrome/Android/Firefox: 'deviceorientationabsolute' with alpha (CCW from true north)
  // - iOS Safari:             'deviceorientation' with webkitCompassHeading (CW from north)
  // Both are in the device frame (portrait top edge); screen.orientation.angle turns
  // them into the bearing of the screen's "up" edge so landscape reads correctly.
  $effect(() => {
    if (!settings.useGeoLocation || !('DeviceOrientationEvent' in window)) return;

    // Once an absolute event fires we ignore the relative fallback.
    let gotAbsolute = false;
    // rAF coalescing: only flush one store update per animation frame.
    let rafPending = false;

    function scheduleFlush() {
      if (rafPending) return;
      rafPending = true;
      requestAnimationFrame(() => {
        rafPending = false;
        vessel.setHeading(latestCompassHeadingRad);
      });
    }

    function onAbsolute(e: DeviceOrientationEvent) {
      if (e.alpha === null) return;
      gotAbsolute = true;
      latestCompassHeadingRad = headingFromAlpha(e.alpha, 'orientation' in screen ? screen.orientation.angle : 0);
      scheduleFlush();
    }

    function onRelative(e: DeviceOrientationEvent) {
      if (gotAbsolute) return; // prefer absolute events when available
      // iOS: webkitCompassHeading is already a CW bearing from true north.
      const webkit = (e as unknown as { webkitCompassHeading?: number }).webkitCompassHeading;
      const screenAngleDeg = 'orientation' in screen ? screen.orientation.angle : 0;
      if (typeof webkit === 'number' && isFinite(webkit)) {
        latestCompassHeadingRad = headingFromWebkitCompass(webkit, screenAngleDeg);
      } else if (e.absolute && e.alpha !== null) {
        latestCompassHeadingRad = headingFromAlpha(e.alpha, screenAngleDeg);
      } else {
        return;
      }
      scheduleFlush();
    }

    window.addEventListener('deviceorientationabsolute', onAbsolute as EventListener);
    window.addEventListener('deviceorientation', onRelative);

    return () => {
      window.removeEventListener('deviceorientationabsolute', onAbsolute as EventListener);
      window.removeEventListener('deviceorientation', onRelative);
      latestCompassHeadingRad = null;
      vessel.setHeading(null);
    };
  });

  function scheduleReconnect() {
    if (reconnectTimer !== null) return;
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      const url = settings.signalkUrl;
      if (url) worker?.postMessage({ type: 'connect', url, serverGen: connection.serverGen });
    }, reconnectDelay);
    reconnectDelay = Math.min(reconnectDelay * 2, 30_000);
  }

  onMount(() => {
    void acquireWakeLock();
    worker = new Worker(
      new URL('./workers/signalk.worker.ts', import.meta.url),
      { type: 'module' },
    );
    worker.onmessage = (e: MessageEvent<WorkerMsg>) => {
      const msg = e.data;
      if (msg.type === 'state') {
        if (msg.serverGen !== connection.serverGen) return;
        if (!settings.useGeoLocation) {
          // Geo mode: browser provides position/heading; SK course data is still used.
          // Otherwise apply every SK state, including one without a position: a lost
          // fix must clear the own-ship marker, not freeze it at the last location.
          vessel.set(fixFromSk(msg.state));
        }
        // Update course/route regardless of geo mode — route is always from SK.
        route.update(settings.signalkHttpUrl, settings.useGeoLocation ? undefined : msg.state.course);
      } else if (msg.type === 'status') {
        connection.setConnected(msg.status === 1);
        if (msg.status === 1) {
          // Successfully connected — reset backoff and re-announce relay subscriptions.
          reconnectDelay = 2000;
          relay.resubscribe();
          // Retry chart list if it failed to load initially (server may not have been
          // ready when we first tried, but the WS connection succeeding means it's up now).
          if (charts.error || Object.keys(charts.available).length === 0) {
            void charts.load(settings.signalkHttpUrl);
          }
          // Same reasoning for the extension list, which decides whether widgets
          // render at all: a stream that just came up is the best evidence we get
          // that a server which was down or restarting is serving again.
          void plotterExtensions.load(settings.signalkHttpUrl);
        } else if (msg.status === 2 || msg.status === 3) {
          // Disconnected or error — hold relay subscribes for the next socket's
          // Connected, then schedule reconnect.
          relay.disconnected();
          if (msg.status === 3) connection.setError('Connection error');
          scheduleReconnect();
        }
        if (msg.status === 2) connection.setError(null);
      } else if (msg.type === 'ais') {
        ais.updateBinary(msg.hot, msg.ids, msg.cold);
      } else if (msg.type === 'delta') {
        relay.feed(msg.values);
      } else {
        connection.setError(`Signal K client failed: ${msg.message}`);
        console.error('[signalk] worker error', msg.message);
        // A connect that throws in the worker never produces a status event, so
        // without this the retry chain stops dead and the app stays offline
        // until the user reloads the page.
        connection.setConnected(false);
        relay.disconnected();
        scheduleReconnect();
      }
    };

    // Pause the worker when the tab goes to background so intermediate state
    // updates don't pile up in the main thread's message queue.  On return,
    // resume (which flushes the latest snapshot) then fast-reconnect if needed.
    const onVisible = () => {
      if (document.visibilityState === 'visible') {
        worker?.postMessage({ type: 'resume' });
        if (!connection.connected) {
          if (reconnectTimer !== null) { clearTimeout(reconnectTimer); reconnectTimer = null; }
          const url = settings.signalkUrl;
          if (url) worker?.postMessage({ type: 'connect', url, serverGen: connection.serverGen });
        }
      } else {
        worker?.postMessage({ type: 'pause' });
      }
    };
    document.addEventListener('visibilitychange', onVisible);

    const onOrientationChange = () => { isLandscape = landscapeMql.matches; };
    landscapeMql.addEventListener('change', onOrientationChange);

    // App-level frame driver: keeps snapped ruler endpoints following live
    // vessel positions — shared world data, synced once regardless of panes.
    const stopRulerSnap = startRulerSnapSync();

    return () => {
      document.removeEventListener('visibilitychange', onVisible);
      landscapeMql.removeEventListener('change', onOrientationChange);
      stopRulerSnap();
      if (reconnectTimer !== null) clearTimeout(reconnectTimer);
      worker?.postMessage({ type: 'disconnect' });
      worker?.terminate();
    };
  });

  onDestroy(() => { releaseWakeLock(); });

  // Charts, resources and auth only depend on the HTTP URL — no WASM needed on main thread.
  // Reload routes and waypoints periodically so changes from other UIs are reflected.
  let resourcePollTimer: ReturnType<typeof setInterval> | null = null;
  $effect(() => {
    const httpUrl  = settings.signalkHttpUrl;
    const interval = settings.resourcePollIntervalSeconds * 1000;
    if (resourcePollTimer !== null) clearInterval(resourcePollTimer);
    const pollResources = () => {
      void routes.load(httpUrl);
      void waypoints.load(httpUrl);
    };
    resourcePollTimer = setInterval(pollResources, interval);
    return () => { if (resourcePollTimer !== null) clearInterval(resourcePollTimer); };
  });

  // No cleanup returned: the store loads read $state synchronously, so this effect re-runs
  // with an unchanged URL and the guard must see that before anything is torn down.
  let lastHttpUrl = '';
  $effect(() => {
    const httpUrl = settings.signalkHttpUrl;
    if (httpUrl === lastHttpUrl) return;
    lastHttpUrl = httpUrl;
    void charts.load(httpUrl);
    void routes.load(httpUrl);
    void waypoints.load(httpUrl);
    void auth.init(httpUrl);
    void plotterExtensions.load(httpUrl);
  });

  // init() checks the login only on page load / server switch. A token can expire
  // (signalk-server default: 1 h) while the plotter stays open, so re-check it
  // periodically and when the page becomes visible again.
  $effect(() => {
    const httpUrl = settings.signalkHttpUrl;
    const AUTH_RECHECK_MS = 60_000;
    const recheck = () => { void auth.revalidate(httpUrl); };
    const timer = setInterval(recheck, AUTH_RECHECK_MS);
    function onPageVisible(): void {
      if (document.visibilityState === 'visible') recheck();
    }
    document.addEventListener('visibilitychange', onPageVisible);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onPageVisible);
    };
  });

  pollVesselInfo({
    httpUrl: () => settings.signalkHttpUrl,
    fetchInfo: fetchVesselInfo,
    apply: (info) => { ais.setInfoCache(info); },
  });

  // Track history: re-init only when the server URL or history depth actually changes.
  // No cleanup returned intentionally: a returned cleanup would run before the guard check on
  // every re-run (e.g. when track color changes via bind:value), clearing the timer before we
  // can see the key is unchanged. The timer variable is managed entirely inside the guard.
  let trackReinitTimer: ReturnType<typeof setTimeout> | null = null;
  let _trackReinitKey = '';
  $effect(() => {
    const httpUrl = settings.signalkHttpUrl;
    const hours   = settings.appearance.track.historyHours;
    const key = `${httpUrl}|${String(hours)}`;
    if (key === _trackReinitKey) return;
    _trackReinitKey = key;
    if (trackReinitTimer !== null) clearTimeout(trackReinitTimer);
    trackReinitTimer = setTimeout(() => {
      void track.init(httpUrl, hours);
      trackReinitTimer = null;
    }, 400);
  });

  let lastUrl = '';
  $effect(() => {
    const url = settings.signalkUrl;
    if (url === lastUrl) return;
    lastUrl = url;
    connection.setConnected(false);
    // The worker replaces the socket without the old one reporting Disconnected.
    relay.disconnected();
    connection.setError(null);
    reconnectDelay = 2000;
    if (reconnectTimer !== null) { clearTimeout(reconnectTimer); reconnectTimer = null; }
    // The new server may never report an own position (no GPS fix, shore server), so
    // nothing would overwrite the old server's own-ship state — drop it here. In geo
    // mode the position belongs to the browser and stays; the route is always from SK.
    if (!settings.useGeoLocation) {
      vessel.set({ position: null, cog: null, sog: null, heading: null });
    }
    route.clear();
    worker?.postMessage({ type: 'connect', url, serverGen: connection.nextServerGen() });
  });

  function handleOpenSettings(tab: SettingsTab): void {
    pickerFor = null;
    settingsComp?.openTo(tab);
  }
  function handleOpenSettingsModal(): void {
    mapComp?.closePopup();
    mapComp1?.closePopup();
    pickerFor = null;
    settingsComp?.open();
  }
  function openChartPickerFor(p: PaneState): void {
    pickerFor = p;
    mapComp?.closePopup();
    mapComp1?.closePopup();
  }
  // Collapsing a pane closes its picker — a deliberate gesture should not
  // covertly retarget the sheet at the surviving pane.
  $effect(() => {
    if (pickerFor === panes[0] && !pane0Visible) pickerFor = null;
    else if (pickerFor === panes[1] && !pane1Visible) pickerFor = null;
  });
  // Rulers are shared world data rendered in BOTH panes — only the initial
  // placement is viewport-relative. It spawns in the BIGGER pane: that is
  // where the user has room to work; outside the split that is the solo pane.
  // (pickerFor tracks the chart picker, not "the last active map", so
  // routing through it would be no less arbitrary.)
  function handleAddRuler(): void {
    pickerFor = null;
    const useSecond = splitOpen ? settings.splitRatio < 0.5 : settings.paneLayout === 'solo1';
    (useSecond ? mapComp1 : mapComp)?.addRuler();
  }
  function handleToggleProjection(): void {
    const p = pickerFor;
    if (!p) return; // only reachable from inside the open sheet
    const target = p === panes[1] ? mapComp1 : mapComp;
    target?.setProjection(p.view.projection === 'mercator' ? 'globe' : 'mercator');
  }

  // A failed raise must be visible: the crew would otherwise assume the alarm
  // is up. Cleared when a later raise succeeds or the crew dismisses it.
  // While a raise is in flight a pending status is shown, so "not answered
  // yet" never looks like "raised". Only the latest tap's outcome is shown:
  // a slow earlier raise must not overwrite a later one's result.
  let mobError = $state<string | null>(null);
  let mobPending = $state(0);
  let mobSeq = 0;
  async function mobRaise() {
    const seq = ++mobSeq;
    mobPending++;
    try {
      await raiseMob(settings.signalkHttpUrl, auth.authHeaders);
      if (seq === mobSeq) mobError = null;
    } catch (e) {
      console.error('[mob] raise failed', e);
      if (seq === mobSeq) mobError = String(e);
    } finally {
      mobPending--;
    }
  }

  function handleExtButton(extensionId: string, btn: ButtonDef): void {
    const { action } = btn;
    if (action.type === 'togglePanel' && action.panel) {
      plotterExtensions.togglePanelFor(extensionId, action.panel);
    } else if (action.type === 'openPanel' && action.panel) {
      plotterExtensions.openPanelFor({ extensionId, panelId: action.panel, isConfig: false });
    }
    // sendMessage not yet implemented (no background runtimes)
  }
</script>

<div style="position: relative; width: 100%; height: 100%;">
  <div class="panes" class:panes--dragging={dividerDragging} bind:this={panesEl} style="--split: {(splitRatio * 100).toFixed(2)}%">
    {#if pane0Visible}
      <div id="pane-primary" class="pane" class:pane--sized={splitOpen}>
        <Map
          bind:this={mapComp}
          pane={panes[0]}
          openSettings={handleOpenSettings}
          onMapClick={() => { pickerFor = null; }}
          chartPickerOpen={pickerFor === panes[0]}
          onOpenChartPicker={() => { openChartPickerFor(panes[0]); }}
        />
      </div>
    {/if}
    <!-- WAI-ARIA "window splitter" pattern: a focusable separator with
         aria-valuenow IS the interactive variant per the ARIA spec; the
         checker doesn't model it. The divider always exists — parked at a
         screen edge it is the handle that OPENS the split (valuenow 100 =
         second pane fully collapsed, 0 = primary pane fully collapsed, per
         the collapsible-splitter pattern). -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div
      class="split-divider"
      class:split-divider--parked-end={settings.paneLayout === 'solo0'}
      class:split-divider--parked-start={settings.paneLayout === 'solo1'}
      role="separator"
      tabindex="0"
      aria-label={splitOpen ? 'Resize panes' : 'Open split view'}
      aria-controls={pane0Visible ? 'pane-primary' : 'pane-second'}
      aria-orientation={isLandscape ? 'vertical' : 'horizontal'}
      aria-valuenow={splitOpen ? Math.round(splitRatio * 100) : settings.paneLayout === 'solo0' ? 100 : 0}
      aria-valuemin={0}
      aria-valuemax={100}
      onpointerdown={onDividerDown}
      onpointermove={onDividerMove}
      onpointerup={onDividerUp}
      onpointercancel={onDividerUp}
      onlostpointercapture={onDividerUp}
      onkeydown={onDividerKey}
    ></div>
    {#if pane1Visible}
      <div id="pane-second" class="pane pane--second">
        <Map
          bind:this={mapComp1}
          pane={panes[1]}
          fpsOwner={!pane0Visible}
          openSettings={handleOpenSettings}
          onMapClick={() => { pickerFor = null; }}
          chartPickerOpen={pickerFor === panes[1]}
          onOpenChartPicker={() => { openChartPickerFor(panes[1]); }}
        />
      </div>
    {/if}
  </div>
  <Settings bind:this={settingsComp} />
  {#if pickerFor}
    <ChartPicker pane={pickerFor} onClose={() => { pickerFor = null; }} onToggleProjection={handleToggleProjection} />
  {/if}
  {#each plotterExtensions.layout as placement (placement.instanceId)}
    {@const manifest = plotterExtensions.extensions.get(placement.extensionId)}
    {@const wDef = manifest?.widgets?.find(w => w.id === placement.widgetId)}
    {#if manifest && wDef}
      <WidgetPanel {placement} widgetDef={wDef} {mapControl} {panelControl} {relay} />
    {:else}
      <WidgetPlaceholder {placement} />
    {/if}
  {/each}
  <ExtPanel {mapControl} {panelControl} {relay} />

  <!-- Consolidated map toolbar -->
  <div class="map-toolbar">
    <button
      class="map-btn"
      title="Settings"
      style="color: {connection.connected ? '#4ade80' : connection.error ? '#f87171' : '#f59e0b'}"
      onclick={handleOpenSettingsModal}
    ><FaIcon icon={faGear} /></button>


    {#each [...plotterExtensions.extensions.entries()] as [extId, manifest] (extId)}
      {#each (manifest.buttons ?? []) as btn (btn.id)}
        {#if btn.slot === 'mapToolbar'}
          {@const op = plotterExtensions.openPanel}
          <button
            class="map-btn"
            class:map-btn--open={op !== null && op.extensionId === extId && !op.isConfig}
            title={btn.title}
            onclick={() => { handleExtButton(extId, btn); }}
          >{btn.icon?.slice(0, 3) ?? '⚙'}</button>
        {/if}
      {/each}
    {/each}


    <div class="map-toolbar-divider"></div>

    <button
      class="map-btn"
      title="Add ruler"
      onclick={handleAddRuler}
    ><FaIcon icon={faRuler} /></button>
  </div>

  <!-- Route planner HUD -->
  {#if routePlanner.active}
    <div style="
      position: absolute; bottom: 32px; left: 50%; transform: translateX(-50%);
      z-index: 20; background: rgba(0,0,0,0.82); color: white;
      border-radius: 10px; padding: 12px 16px; min-width: 260px; max-width: 380px;
      box-shadow: 0 4px 16px rgba(0,0,0,0.5);
      display: flex; flex-direction: column; gap: 10px;
      font-size: 14px;
    ">
      <div style="display: flex; align-items: center; justify-content: space-between; gap: 12px;">
        <span style="color: #64c8ff; font-weight: 600; font-size: 15px;">
          {routePlanner.totalDistanceNm.toFixed(2)} NM
        </span>
        <span style="color: #aaa; font-size: 13px;">
          {routePlanner.waypoints.length} waypoint{routePlanner.waypoints.length !== 1 ? 's' : ''}
        </span>
      </div>

      {#if auth.isLoggedIn}
        <div style="display: flex; gap: 6px; align-items: center;">
          <input
            type="text"
            placeholder="Route name…"
            bind:value={routePlanner.name}
            onkeydown={(e) => { if (e.key === 'Enter' && !e.isComposing && canSaveRoute) void handleSaveRoute(); }}
            style="
              flex: 1; background: rgba(255,255,255,0.1); border: 1px solid rgba(255,255,255,0.25);
              border-radius: 6px; color: white; padding: 5px 8px; font-size: 13px; outline: none;
            "
          />
          <button
            title={routePlanner.editingRouteUuid ? 'Update route' : 'Save as route'}
            disabled={!canSaveRoute}
            onclick={handleSaveRoute}
            style="
              background: rgba(100,200,100,0.8); border: none; outline: none; color: white;
              padding: 5px 10px; border-radius: 6px; cursor: pointer; font-size: 13px;
              opacity: {!canSaveRoute ? 0.4 : 1};
            "
          >{plannerSaving ? '…' : routePlanner.editingRouteUuid ? 'Update' : 'Save'}</button>
        </div>
        {#if plannerError}
          <div style="color: #fca5a5; font-size: 12px;">{plannerError}</div>
        {/if}
        {#if plannerReanchoring}
          <div style="color: #aaa; font-size: 12px;">Route saved — re-anchoring navigation…</div>
        {/if}
      {/if}

      {#if plannerDiscardConfirm}
        <div style="background: rgba(255,80,80,0.15); border: 1px solid rgba(255,80,80,0.4); border-radius: 8px; padding: 8px 10px; display: flex; flex-direction: column; gap: 8px;">
          <span style="font-size: 13px; color: #fca5a5;">{routePlanner.editingRouteUuid ? 'Discard changes to this route?' : 'Discard route and all waypoints?'}</span>
          <div style="display: flex; gap: 8px; justify-content: flex-end;">
            <button
              onclick={() => plannerDiscardConfirm = false}
              style="background: rgba(255,255,255,0.12); border: none; outline: none; color: #ccc;
                     padding: 4px 12px; border-radius: 6px; cursor: pointer; font-size: 13px;">Cancel</button>
            <button
              onclick={closePlanner}
              style="background: rgba(255,80,80,0.7); border: none; outline: none; color: white;
                     padding: 4px 12px; border-radius: 6px; cursor: pointer; font-size: 13px;">Discard</button>
          </div>
        </div>
      {:else}
        <div style="display: flex; justify-content: flex-end;">
          <button
            onclick={handleDiscard}
            disabled={plannerReanchoring}
            title="Discard and exit route planner"
            style="
              background: rgba(255,255,255,0.12); border: none; outline: none; color: #ccc;
              padding: 5px 14px; border-radius: 6px; cursor: pointer; font-size: 13px;
              opacity: {plannerReanchoring ? 0.4 : 1};
            ">Discard</button>
        </div>
      {/if}
    </div>
  {/if}

  <!-- Rejected course/resource commands from map popups (either pane) and from discarded planner saves -->
  {#if commandFailures.list.length > 0}
    <div class="map-command-errors">
      {#each commandFailures.list as failure (failure.target)}
        <div class="map-command-error" role="alert">
          <strong>{failure.action} failed</strong>
          <span>{failure.detail}</span>
          <button class="map-command-error-dismiss" title="Dismiss" aria-label="Dismiss" onclick={() => { commandFailures.dismiss(failure.target); }}>✕</button>
        </div>
      {/each}
    </div>
  {/if}

  <!-- MOB (Man Overboard) button — bottom-right -->
  <div class="mob-container">
    {#if mobError}
      <div class="mob-error" role="alert">
        <strong>MOB alarm NOT raised</strong>
        <span>{mobError}</span>
        <button class="mob-error-dismiss" title="Dismiss" aria-label="Dismiss" onclick={() => { mobError = null; }}>✕</button>
      </div>
    {/if}
    {#if mobPending > 0}
      <div class="mob-pending" role="status">Raising MOB alarm… not confirmed yet</div>
    {/if}
    <button class="mob-btn" onclick={() => void mobRaise()} title="Man Overboard — raise alarm">
      <svg viewBox="0 0 24 24" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
        <path d="M12.0166 9.49274C13.5334 9.49274 14.763 8.26315 14.763 6.74637C14.763 5.22959 13.5334 4 12.0166 4C10.4998 4 9.27023 5.22959 9.27023 6.74637C9.27023 8.26315 10.4998 9.49274 12.0166 9.49274Z" fill="currentColor"/>
        <path d="M3.19527 5.01658C3.95467 4.89904 4.66549 5.41932 4.78302 6.17867L5.24894 9.1881L9.23398 10.7149H14.7992L18.7843 9.1881L19.2501 6.17867C19.3676 5.41932 20.0786 4.89904 20.8379 5.01658C21.5973 5.13412 22.1175 5.84498 22 6.60434L21.2919 11.1786L16.6542 12.9795L16.6542 15.4348L16.0165 15.9348C14.7965 16.7848 13.4065 17.2148 12.0165 17.2148C10.6265 17.2148 9.23651 16.7848 8.01651 15.9348L7.37886 15.4348L7.37891 12.9795L2.74124 11.1786L2.03314 6.60434C1.91561 5.84498 2.43588 5.13412 3.19527 5.01658Z" fill="currentColor"/>
        <path d="M12 19.1948C13.39 19.1948 14.78 18.7648 16 17.9148C17.22 18.7648 18.61 19.2348 20 19.2348H22V21.2348H20C18.62 21.2348 17.26 20.8948 16 20.2448C14.74 20.8948 13.37 21.2148 12 21.2148C10.63 21.2148 9.26 20.8848 8 20.2448C6.74 20.8848 5.38 21.2348 4 21.2348H2V19.2348H4C5.39 19.2348 6.78 18.7648 8 17.9148C9.22 18.7648 10.61 19.1948 12 19.1948Z" fill="currentColor"/>
      </svg>
    </button>
  </div>

</div>

<style>
  .map-toolbar {
    position: absolute;
    top: 10px;
    left: 10px;
    z-index: 10;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  /* Dual-pane container. Split along the longer viewport edge: side-by-side
     in landscape, stacked in portrait. Single pane = one flex child. */
  .panes {
    position: absolute;
    inset: 0;
    display: flex;
  }
  .pane {
    position: relative;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
  }
  /* When split, pane 0 takes the persisted share of the split axis
     (minus half the 2px divider); pane 1 fills the rest. The transition is
     the release "bounce": a drag can leave the divider outside the 20-80%
     band, and letting go animates it back to the clamped ratio (or the
     edge, when closing). During a drag it is off so the divider tracks the
     pointer exactly. */
  .pane--sized {
    flex: 0 0 calc(var(--split, 50%) - 1px);
    transition: flex-basis 200ms ease;
  }
  .panes--dragging .pane--sized { transition: none; }

  /* The divider element is the visible 2px line itself — same footprint as
     the old pane border. Grabbability comes from the pseudo-elements. The
     line is a gradient with a transparent window under the grab handle
     (48px pill + border), so it doesn't show through the translucent pill. */
  .split-divider {
    flex: 0 0 2px;
    position: relative;
    z-index: 5; /* wins over bare pane content (map canvas) but stays below chrome UI (toolbar, nav-stack, popups all z-index >= 10) so it never swallows their clicks */
    touch-action: none;
    outline-offset: 2px;
  }
  /* Invisible 44px grab zone — pseudo-elements participate in hit testing,
     so the touch target extends over the charts without any visible gutter. */
  .split-divider::before {
    content: '';
    position: absolute;
  }
  /* Grab handle: dark pill with three dots, FAB-styled so it reads on both
     light and dark charts. */
  .split-divider::after {
    content: '';
    position: absolute;
    left: 50%;
    top: 50%;
    transform: translate(-50%, -50%);
    border-radius: 9px;
    border: 1px solid rgba(255, 255, 255, 0.25);
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.35);
    background-color: rgba(0, 0, 0, 0.6);
    background-image: radial-gradient(circle, rgba(255, 255, 255, 0.85) 2px, transparent 2.6px);
    background-position: center;
  }
  @media (orientation: landscape) {
    .panes { flex-direction: row; }
    .split-divider {
      cursor: col-resize;
      background: linear-gradient(to bottom, #000 calc(50% - 26px), transparent calc(50% - 26px) calc(50% + 26px), #000 calc(50% + 26px));
    }
    .split-divider::before { inset: 0 -21px; }
    /* Parked at an edge: no line to draw, and the grab zone extends inward
       only (the outward half would be offscreen). --parked-end = right edge
       (pane 1 collapsed), --parked-start = left edge (pane 0 collapsed). */
    .split-divider--parked-end, .split-divider--parked-start { background: none; }
    .split-divider--parked-end::before   { inset: 0 0 0 -42px; }
    .split-divider--parked-start::before { inset: 0 -42px 0 0; }
    /* 48px tall, 16px tile → exactly three dots stacked vertically. */
    .split-divider::after { width: 18px; height: 48px; background-size: 18px 16px; background-repeat: repeat-y; }
  }
  @media (orientation: portrait) {
    .panes { flex-direction: column; }
    .split-divider {
      cursor: row-resize;
      background: linear-gradient(to right, #000 calc(50% - 26px), transparent calc(50% - 26px) calc(50% + 26px), #000 calc(50% + 26px));
    }
    .split-divider::before { inset: -21px 0; }
    /* Parked at the bottom (--parked-end, pane 1 collapsed) or top
       (--parked-start, pane 0 collapsed) edge: grab zone extends inward only. */
    .split-divider--parked-end, .split-divider--parked-start { background: none; }
    .split-divider--parked-end::before   { inset: -42px 0 0 0; }
    .split-divider--parked-start::before { inset: 0 0 -42px 0; }
    /* 48px wide, 16px tile → exactly three dots in a row. */
    .split-divider::after { width: 48px; height: 18px; background-size: 16px 18px; background-repeat: repeat-x; }
  }

  .map-btn {
    background: rgba(0,0,0,0.7);
    border: none;
    border-bottom: 2px solid transparent;
    color: white;
    padding: 10px 12px;
    border-radius: 6px;
    cursor: pointer;
    font-size: 16px;
    transition: background 0.15s, color 0.15s;
    min-width: 44px;
    text-align: center;
  }
  @media (hover: hover) and (pointer: fine) {
    .map-btn:hover:not(:disabled)  { background: rgba(40,40,80,0.9); }
  }
  .map-btn:disabled              { opacity: 0.35; cursor: default; }
  .map-btn--open                 { background: rgba(80,100,140,0.85); border-bottom: 2px solid rgba(150,200,255,0.8); }
  @media (hover: hover) and (pointer: fine) {
    .map-btn--open:hover:not(:disabled)  { background: rgba(90,115,160,0.9); }
  }

  .map-toolbar-divider {
    height: 1px;
    background: rgba(255,255,255,0.15);
    margin: 2px 0;
  }


  .map-command-errors {
    position: absolute;
    top: 10px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 20;
    width: max-content;
    max-width: min(360px, calc(100% - 20px));
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .map-command-error {
    position: relative;
    background: rgba(127,29,29,0.95);
    border: 2px solid #fca5a5;
    border-radius: 8px;
    color: white;
    padding: 8px 28px 8px 10px;
    font-size: 13px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .map-command-error span { color: #fecaca; font-size: 12px; overflow-wrap: anywhere; }
  .map-command-error-dismiss {
    position: absolute;
    top: 4px;
    right: 4px;
    background: none;
    border: none;
    color: #fecaca;
    cursor: pointer;
    font-size: 13px;
    padding: 2px 4px;
  }

  .mob-container {
    position: absolute;
    bottom: 20px;
    right: 16px;
    z-index: 20;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 6px;
  }

  .mob-btn {
    background: #b91c1c;
    border: 2px solid #fca5a5;
    color: white;
    font-size: 14px;
    font-weight: 800;
    letter-spacing: 0.08em;
    padding: 10px 18px;
    border-radius: 8px;
    cursor: pointer;
    box-shadow: 0 2px 12px rgba(185,28,28,0.6);
    transition: background 0.15s, transform 0.1s;
    width: 52px;
    height: 52px;
    padding: 10px;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .mob-btn svg { width: 100%; height: 100%; display: block; }
  @media (hover: hover) and (pointer: fine) {
    .mob-btn:hover { background: #991b1b; transform: scale(1.04); }
  }
  .mob-btn:active { transform: scale(0.97); }

  .mob-pending {
    max-width: 260px;
    background: rgba(120,53,15,0.95);
    border: 2px solid #fcd34d;
    border-radius: 8px;
    color: #fef3c7;
    padding: 6px 10px;
    font-size: 12px;
    font-weight: 600;
    box-shadow: 0 2px 12px rgba(0,0,0,0.5);
  }

  .mob-error {
    position: relative;
    max-width: 260px;
    background: rgba(127,29,29,0.95);
    border: 2px solid #fca5a5;
    border-radius: 8px;
    color: white;
    padding: 8px 28px 8px 10px;
    font-size: 13px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    box-shadow: 0 2px 12px rgba(0,0,0,0.5);
  }
  .mob-error span { color: #fecaca; font-size: 12px; overflow-wrap: anywhere; }
  .mob-error-dismiss {
    position: absolute;
    top: 4px;
    right: 4px;
    background: none;
    border: none;
    color: #fecaca;
    cursor: pointer;
    font-size: 13px;
    padding: 2px 4px;
  }
</style>
