import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { auth } from './auth.svelte';
import { memStorage } from './testStorage';

const BASE = 'http://sk.local:3000';

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
}

/** Fake signalk-server: no /signalk/v1/auth/validate route (404), loginStatus answers `status`. */
function serverReporting(loginStatus: Record<string, unknown>) {
  return vi.fn((url: string) => Promise.resolve(
    url === `${BASE}/skServer/loginStatus` ? json(200, loginStatus) : json(404, {}),
  ));
}

function storeToken(token: string): void {
  localStorage.setItem('sk-auth', JSON.stringify({ serverBase: BASE, token, username: 'skipper' }));
}

beforeEach(() => {
  vi.stubGlobal('localStorage', memStorage());
});

afterEach(() => {
  auth.logout();
  vi.unstubAllGlobals();
});

describe('auth.init', () => {
  it('drops a stored token the server no longer accepts', async () => {
    storeToken('expired-jwt');
    vi.stubGlobal('fetch', serverReporting({ status: 'notLoggedIn', authenticationRequired: true }));

    await auth.init(BASE);

    expect(auth.isLoggedIn).toBe(false);
    expect(auth.authHeaders).toEqual({});
    expect(localStorage.getItem('sk-auth')).toBeNull();
  });

  it('keeps a stored token the server accepts', async () => {
    storeToken('live-jwt');
    const fetchMock = serverReporting({ status: 'loggedIn', authenticationRequired: true, username: 'skipper' });
    vi.stubGlobal('fetch', fetchMock);

    await auth.init(BASE);

    expect(auth.isLoggedIn).toBe(true);
    expect(auth.authHeaders).toEqual({ Authorization: 'Bearer live-jwt' });
    expect(fetchMock).toHaveBeenCalledWith(`${BASE}/skServer/loginStatus`, expect.objectContaining({
      headers: { Authorization: 'Bearer live-jwt' },
    }));
  });

  it('reports a cookie session when no token is stored', async () => {
    vi.stubGlobal('fetch', serverReporting({ status: 'loggedIn', authenticationRequired: true, username: 'skipper' }));

    await auth.init(BASE);

    expect(auth.isLoggedIn).toBe(true);
    expect(auth.username).toBe('skipper');
    expect(auth.authHeaders).toEqual({});
  });

  it('keeps the stored token when the server cannot answer', async () => {
    storeToken('maybe-live-jwt');
    vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new TypeError('Failed to fetch'))));

    await auth.init(BASE);

    expect(auth.isLoggedIn).toBe(true);
  });

  it('drops a stored token an older server rejects with 401 (signalk-server <= 2.22, no read-only access)', async () => {
    storeToken('expired-jwt');
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response('bad auth token', { status: 401 }))));

    await auth.init(BASE);

    expect(auth.isLoggedIn).toBe(false);
    expect(localStorage.getItem('sk-auth')).toBeNull();
  });

  it('drops an expired token on a cross-origin server with default (wildcard) CORS', async () => {
    storeToken('expired-jwt');
    // signalk-server's default CORS answers 'Access-Control-Allow-Origin: *',
    // which the browser rejects for a credentials:'include' request.
    vi.stubGlobal('fetch', vi.fn((url: string, opts?: RequestInit) => opts?.credentials === 'include'
      ? Promise.reject(new TypeError('Failed to fetch'))
      : Promise.resolve(url === `${BASE}/skServer/loginStatus`
        ? json(200, { status: 'notLoggedIn', authenticationRequired: true })
        : json(404, {}))));

    await auth.init(BASE);

    expect(auth.isLoggedIn).toBe(false);
  });

  it('does not adopt a session cookie that only a cross-origin credentialed request carries', async () => {
    // Writes are sent with the default 'same-origin' credentials, so a session
    // visible only with credentials:'include' cannot authorize them.
    vi.stubGlobal('fetch', vi.fn((url: string, opts?: RequestInit) => Promise.resolve(
      url === `${BASE}/skServer/loginStatus`
        ? json(200, opts?.credentials === 'include'
          ? { status: 'loggedIn', authenticationRequired: true, username: 'admin' }
          : { status: 'notLoggedIn', authenticationRequired: true })
        : json(404, {}))));

    await auth.init(BASE);

    expect(auth.isLoggedIn).toBe(false);
  });
});

/**
 * Fake same-origin signalk-server holding the JAUTHENTICATION session cookie:
 * login sets it, PUT /signalk/v1/auth/logout clears it, loginStatus reports it.
 */
function cookieServer() {
  const state = { cookie: false, tokenValid: true };
  const fetchMock = vi.fn((url: string, opts?: RequestInit) => {
    if (url === `${BASE}/signalk/v1/auth/login`) {
      state.cookie = true;
      return Promise.resolve(json(200, { token: 'fresh-jwt' }));
    }
    if (url === `${BASE}/signalk/v1/auth/logout` && opts?.method === 'PUT') {
      state.cookie = false;
      return Promise.resolve(json(200, 'Logout OK'));
    }
    if (url === `${BASE}/skServer/loginStatus`) {
      const loggedIn = state.cookie && state.tokenValid;
      return Promise.resolve(json(200, loggedIn
        ? { status: 'loggedIn', authenticationRequired: true, username: 'skipper' }
        : { status: 'notLoggedIn', authenticationRequired: true }));
    }
    return Promise.resolve(json(404, {}));
  });
  return { state, fetchMock };
}

describe('auth.logout', () => {
  it('stays logged out after a reload on a same-origin install', async () => {
    const { fetchMock } = cookieServer();
    vi.stubGlobal('fetch', fetchMock);
    await auth.login(BASE, 'skipper', 'pw');

    auth.logout();
    await vi.waitFor(() => { expect(fetchMock).toHaveBeenCalledWith(`${BASE}/signalk/v1/auth/logout`, expect.anything()); });
    await auth.init(BASE); // page reload

    expect(auth.isLoggedIn).toBe(false);
  });

  it('is not undone by a session check that was already in flight', async () => {
    const pending = Promise.withResolvers<Response>();
    vi.stubGlobal('fetch', vi.fn((url: string) => url === `${BASE}/skServer/loginStatus`
      ? pending.promise
      : Promise.resolve(json(200, 'Logout OK'))));
    const init = auth.init(BASE);

    auth.logout();
    pending.resolve(json(200, { status: 'loggedIn', authenticationRequired: true, username: 'skipper' }));
    await init;

    expect(auth.isLoggedIn).toBe(false);
  });
});

describe('auth.revalidate', () => {
  it('drops a token that expires while the app stays open', async () => {
    const { state, fetchMock } = cookieServer();
    vi.stubGlobal('fetch', fetchMock);
    await auth.login(BASE, 'skipper', 'pw');

    state.tokenValid = false; // an hour later
    await auth.revalidate(BASE);

    expect(auth.isLoggedIn).toBe(false);
    expect(auth.authHeaders).toEqual({});
  });
});
