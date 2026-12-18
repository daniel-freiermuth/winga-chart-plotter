const STORAGE_KEY = 'sk-auth';

interface StoredAuth { serverBase: string; token: string; username: string; }

let _token: string | null = $state(null);
let _username: string | null = $state(null);
let _loading: boolean = $state(false);
let _error: string | null = $state(null);
let _serverBase: string | null = null;
/** Bumped on every login/logout/server switch so a stale probe result is dropped. */
let _generation = 0;

function loadFromStorage(serverBase: string): void {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const stored = JSON.parse(raw) as StoredAuth;
      if (stored.serverBase === serverBase) {
        _token    = stored.token;
        _username = stored.username;
        return;
      }
    }
  } catch { /* ignore corrupt storage */ }
  _token    = null;
  _username = null;
}

function saveToStorage(serverBase: string, token: string, username: string): void {
  localStorage.setItem(STORAGE_KEY, JSON.stringify({ serverBase, token, username } satisfies StoredAuth));
}

/**
 * Ask the server whether the current token (or the browser's session cookie on
 * same-origin installs) is still accepted. signalk-server has no
 * /signalk/v1/auth/validate route; /skServer/loginStatus answers 'notLoggedIn'
 * for an expired or revoked token instead of failing. A bare cookie session is
 * adopted as a login only when `adoptCookieSession` (page load / URL change).
 */
async function probe(serverBase: string, adoptCookieSession: boolean): Promise<void> {
  const generation = _generation;
  try {
    const bearer = _token && _token !== 'cookie' ? _token : null;
    // Default 'same-origin' credentials: the session cookie goes along exactly
    // when it goes along with the writes (wasm skrest, plotterext-host), so a
    // session seen here is one the writes can use. 'include' would also trip
    // signalk-server's default wildcard CORS when combined with a Bearer token.
    const res = await fetch(`${serverBase}/skServer/loginStatus`,
      bearer ? { headers: { Authorization: `Bearer ${bearer}` } } : {});
    // signalk-server <= 2.22 answers a rejected token with 401 when read-only
    // access is off; a request without credentials is never 401'd there.
    let rejected: boolean;
    let data: { status?: string; authenticationRequired?: boolean; username?: string } = {};
    if (res.status === 401) {
      rejected = true;
    } else if (!res.ok) {
      return; // older/other server — keep what we have
    } else {
      data = await res.json() as typeof data;
      rejected = data.status !== 'loggedIn' && data.authenticationRequired === true;
    }
    // A login, logout or server switch since the request went out wins.
    if (generation !== _generation || serverBase !== _serverBase) return;
    if (data.status === 'loggedIn') {
      if (!_token && adoptCookieSession) {
        _token    = 'cookie';  // sentinel — cookie auth, no JWT to store
        _username = data.username ?? '(session)';
      }
    } else if (rejected && _token) {
      // Token or session expired or revoked — clear it.
      _token    = null;
      _username = null;
      localStorage.removeItem(STORAGE_KEY);
    }
  } catch { /* server unreachable — keep what we have */ }
}

function createAuth() {
  return {
    get isLoggedIn() { return _token !== null; },
    get username()   { return _username; },
    get token()      { return _token; },
    get loading()    { return _loading; },
    get error()      { return _error; },

    get authHeaders(): Record<string, string> {
      return (_token && _token !== 'cookie') ? { Authorization: `Bearer ${_token}` } : {};
    },

    /** Call whenever the server URL changes — loads the stored token for that server. */
    async init(serverBase: string): Promise<void> {
      _serverBase = serverBase;
      loadFromStorage(serverBase);
      await probe(serverBase, true);
    },

    /** Re-check the current login with the server; drops it once the server stops accepting it. */
    async revalidate(serverBase: string): Promise<void> {
      await probe(serverBase, false);
    },

    async login(serverBase: string, username: string, password: string): Promise<void> {
      _serverBase = serverBase;
      _loading = true;
      _error   = null;
      try {
        const res = await fetch(`${serverBase}/signalk/v1/auth/login`, {
          method:  'POST',
          headers: { 'Content-Type': 'application/json' },
          body:    JSON.stringify({ username, password }),
        });
        if (res.status === 401) { _error = 'Invalid username or password.'; return; }
        if (res.status === 501) { _error = 'This server does not support authentication.'; return; }
        if (!res.ok)            { _error = `Login failed (${String(res.status)}).`; return; }

        const data = await res.json() as { token?: string };
        if (!data.token) { _error = 'Server returned no token.'; return; }

        _generation++;
        _token    = data.token;
        _username = username;
        saveToStorage(serverBase, data.token, username);
      } catch (e) {
        _error = `Connection error: ${String(e)}`;
      } finally {
        _loading = false;
      }
    },

    logout(): void {
      _generation++;
      _token    = null;
      _username = null;
      _error    = null;
      localStorage.removeItem(STORAGE_KEY);
      // login() also left a JAUTHENTICATION session cookie on same-origin
      // installs; only the server can clear it (httpOnly). Without this the
      // next init() would find that session and log the user back in.
      if (_serverBase !== null) {
        fetch(`${_serverBase}/signalk/v1/auth/logout`, { method: 'PUT', credentials: 'include' })
          .catch(() => { /* offline — the session cookie expires on its own */ });
      }
    },
  };
}

export const auth = createAuth();
