export interface ApiState {
  locale: string;
  user: { csrfToken?: string } | null;
  pageController?: AbortController | null;
}
export type ApiRequestOptions = Omit<RequestInit, 'body'> & { body?: BodyInit | Record<string, unknown> | unknown[] | null; timeoutMs?: number };
// Reads must answer quickly; mutations get a longer bound.
const GET_TIMEOUT_MS = 30000;
const MUTATION_TIMEOUT_MS = 120000;
// Work on the whole database or library: same limit as the Go server (allowLongRequest).
const LONG_TIMEOUT_MS = 30 * 60000;
const LONG_REQUEST = /^\/api\/(backup\/|sync$|me\/server\/sync$|admin\/(consolidate-history|integrity-cleanup|repair-library-names|cleanup-unassigned-history|users\/sync-deleted)$)/;
export function createAPI(state: ApiState, updateUserUI: () => unknown, navigate: (path: string) => unknown) {
  // The timer stays armed until `consume` finishes, so a stalled JSON body is
  // bounded too, not only the response headers.
  async function exchange<T>(url: string, options: ApiRequestOptions, consume: (response: Response) => Promise<T>): Promise<T> {
    const { timeoutMs: requestedTimeout, ...rest } = options;
    const method = (rest.method || 'GET').toUpperCase();
    const headers = new Headers(rest.headers);
    let body = rest.body;
    if (body && typeof body === 'object' && !(body instanceof FormData) && !(body instanceof Blob) && !(body instanceof ArrayBuffer) && !ArrayBuffer.isView(body) && !(body instanceof URLSearchParams) && !(body instanceof ReadableStream)) {
      headers.set('Content-Type', 'application/json');
      body = JSON.stringify(body);
    }
    if (state.user?.csrfToken && ['POST', 'PUT', 'PATCH', 'DELETE'].includes(method)) headers.set('X-CSRF-Token', state.user.csrfToken);
    const opts: RequestInit = { ...rest, headers, body: body as BodyInit | null | undefined };
    if (!opts.signal && method === 'GET' && state.pageController) opts.signal = state.pageController.signal;
    const timeoutMs = requestedTimeout ?? (method === 'GET' ? GET_TIMEOUT_MS : LONG_REQUEST.test(url) ? LONG_TIMEOUT_MS : MUTATION_TIMEOUT_MS);
    const sourceSignal = opts.signal;
    const controller = new AbortController();
    let timedOut = false;
    const abort = () => controller.abort(sourceSignal?.reason);
    if (sourceSignal?.aborted) abort();
    else sourceSignal?.addEventListener('abort', abort, { once: true });
    opts.signal = controller.signal;
    const timer = timeoutMs > 0 ? setTimeout(() => { timedOut = true; controller.abort(); }, timeoutMs) : undefined;
    try {
      const response = await fetch(url, opts);
      if (response.status === 401 && !url.includes('/api/auth/me') && !url.includes('/api/auth/login')) {
        state.user = null;
        updateUserUI();
        navigate('/login');
        throw new Error(state.locale === 'fr' ? 'Session expirée' : 'Session expired');
      }
      return await consume(response);
    } catch (error) {
      if (timedOut && !sourceSignal?.aborted) throw new Error(state.locale === 'fr' ? 'Le serveur ne répond pas. Réessayez dans quelques instants.' : 'The server did not respond. Please try again shortly.');
      throw error;
    } finally { clearTimeout(timer); sourceSignal?.removeEventListener('abort', abort); }
  }
  return {
    // Raw responses: the bound covers the headers; callers read the body.
    request(url: string, options: ApiRequestOptions = {}): Promise<Response> { return exchange(url, options, async (response) => response); },
    async readJSON<T = unknown>(response: Response): Promise<T> {
      if (!response.ok) {
        const error = await response.json().catch(() => ({})) as { error?: string };
        throw new Error(error.error || `Erreur HTTP ${response.status}`);
      }
      return response.json() as Promise<T>;
    },
    getJSON<T = unknown>(url: string, options: { signal?: AbortSignal; timeoutMs?: number } = {}): Promise<T> { return exchange(url, options, (response) => this.readJSON<T>(response)); },
    postJSON<T = unknown>(url: string, body: ApiRequestOptions['body']): Promise<T> { return exchange(url, { method: 'POST', body }, (response) => this.readJSON<T>(response)); },
    patchJSON<T = unknown>(url: string, body: ApiRequestOptions['body']): Promise<T> { return exchange(url, { method: 'PATCH', body }, (response) => this.readJSON<T>(response)); },
    delete<T = unknown>(url: string): Promise<T> { return exchange(url, { method: 'DELETE' }, (response) => this.readJSON<T>(response)); }
  };
}
