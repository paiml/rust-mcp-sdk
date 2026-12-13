/**
 * Behaviour tests for the widget-runtime host-fidelity fixes (Phase 130).
 *
 * These run in vitest's default node environment. No DOM library is used:
 * windows are hand-rolled fakes that keep a listener list and answer
 * `postMessage` by invoking the other side's `message` listeners with
 * `{ data, origin, source }`, where `source` is the sending fake.
 */

import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '../src/app';
import { AppBridge, externalLinkHref } from '../src/app-bridge';
import { PostMessageTransport } from '../src/transport';
import { installCompat } from '../src/compat';
import { firstTextOf } from '../src/utils';

// =============================================================================
// Fake-window harness
// =============================================================================

type Listener = (event: { data: unknown; origin: string; source: unknown }) => void;

interface FakeWindow {
  listeners: Listener[];
  posted: Array<Record<string, unknown>>;
  parent?: FakeWindow;
  origin: string;
  location: { origin: string };
  addEventListener(type: string, listener: Listener): void;
  removeEventListener(type: string, listener: Listener): void;
  postMessage(message: unknown, targetOrigin: string): void;
}

type Responder = (message: Record<string, unknown>) => Record<string, unknown> | undefined;

function makeFakeWindow(onPost?: (message: Record<string, unknown>) => void): FakeWindow {
  const win: FakeWindow = {
    listeners: [],
    posted: [],
    origin: 'null',
    location: { origin: 'null' },
    addEventListener(type, listener) {
      if (type === 'message') {
        win.listeners.push(listener);
      }
    },
    removeEventListener(type, listener) {
      if (type === 'message') {
        win.listeners = win.listeners.filter((l) => l !== listener);
      }
    },
    postMessage(message) {
      const record = message as Record<string, unknown>;
      win.posted.push(record);
      onPost?.(record);
    },
  };
  return win;
}

/** Deliver `data` to every `message` listener of `target`, as if sent by `source`. */
function deliver(target: FakeWindow, data: unknown, source: FakeWindow): void {
  for (const listener of [...target.listeners]) {
    listener({ data, origin: 'null', source });
  }
}

/** Let pending promise callbacks and zero-delay timers run. */
function flush(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

/**
 * A widget window whose parent answers each request through `respond`.
 * The widget window is installed as the global `window`.
 */
function installWidgetWithParent(respond: Responder): { widget: FakeWindow; parent: FakeWindow } {
  const widget = makeFakeWindow();
  const parent = makeFakeWindow((message) => {
    const reply = respond(message);
    if (reply) {
      setTimeout(() => deliver(widget, reply, parent), 0);
    }
  });
  widget.parent = parent;
  (globalThis as Record<string, unknown>).window = widget;
  return { widget, parent };
}

/** The parent's default answer to the App handshake. */
function answerInitialize(message: Record<string, unknown>): Record<string, unknown> | undefined {
  if (message.method === 'ui/initialize') {
    return { jsonrpc: '2.0', id: message.id, result: { hostContext: {} } };
  }
  return undefined;
}

afterEach(() => {
  delete (globalThis as Record<string, unknown>).window;
  vi.restoreAllMocks();
});

// =============================================================================
// App.updateModelContext (D-12)
// =============================================================================

describe('App.updateModelContext', () => {
  it('updateModelContext resolves on an empty result', async () => {
    const { parent } = installWidgetWithParent((message) => {
      if (message.method === 'ui/update-model-context') {
        return { jsonrpc: '2.0', id: message.id, result: {} };
      }
      return answerInitialize(message);
    });

    const app = new App({ name: 'fidelity', version: '1.0.0' });
    await app.connect();
    await expect(app.updateModelContext({ selection: ['w-6', 'w-8'] })).resolves.toBeUndefined();

    const updates = parent.posted.filter((m) => m.method === 'ui/update-model-context');
    expect(updates).toHaveLength(1);
    expect(updates[0].params).toEqual({ selection: ['w-6', 'w-8'] });
    app.destroy();
  });

  it('updateModelContext rejects with the host error message', async () => {
    installWidgetWithParent((message) => {
      if (message.method === 'ui/update-model-context') {
        return { jsonrpc: '2.0', id: message.id, error: { code: -32000, message: 'context rejected' } };
      }
      return answerInitialize(message);
    });

    const app = new App({ name: 'fidelity', version: '1.0.0' });
    await app.connect();
    await expect(app.updateModelContext({ selection: [] })).rejects.toThrow(/context rejected/);
    app.destroy();
  });
});

// =============================================================================
// JSON-RPC ids: string or number (gap 6), and the onSend hook (gap 4)
// =============================================================================

describe('PostMessageTransport ids and onSend', () => {
  it('string id request is answered with the same string id', async () => {
    const host = makeFakeWindow();
    const widget = makeFakeWindow();
    (globalThis as Record<string, unknown>).window = host;

    const onSend = vi.fn();
    const transport = new PostMessageTransport({ targetWindow: widget as unknown as Window, targetOrigin: '*', onSend });
    transport.onRequest(async (method) => ({ content: [{ type: 'text', text: `handled ${method}` }] }));

    deliver(host, { jsonrpc: '2.0', id: 'm-1', method: 'tools/call', params: {} }, widget);
    await flush();

    expect(widget.posted).toHaveLength(1);
    expect(widget.posted[0].id).toBe('m-1');
    expect(widget.posted[0].result).toEqual({ content: [{ type: 'text', text: 'handled tools/call' }] });
    expect(onSend).toHaveBeenCalledTimes(1);
    expect(onSend.mock.calls[0][0]).toBe(widget.posted[0]);
    transport.destroy();
  });

  it('numeric id request is still answered with the same numeric id', async () => {
    const host = makeFakeWindow();
    const widget = makeFakeWindow();
    (globalThis as Record<string, unknown>).window = host;

    const transport = new PostMessageTransport({ targetWindow: widget as unknown as Window, targetOrigin: '*' });
    transport.onRequest(async () => ({}));

    deliver(host, { jsonrpc: '2.0', id: 7, method: 'ui/message', params: {} }, widget);
    await flush();

    expect(widget.posted).toHaveLength(1);
    expect(widget.posted[0].id).toBe(7);
    transport.destroy();
  });

  it('unknown string id response is ignored', async () => {
    const host = makeFakeWindow();
    const widget = makeFakeWindow();
    (globalThis as Record<string, unknown>).window = host;

    const transport = new PostMessageTransport({ targetWindow: widget as unknown as Window, targetOrigin: '*' });
    let settled = false;
    const pending = transport.send('tools/call', { name: 'noop' }).then(
      () => { settled = true; },
      () => { settled = true; },
    );

    expect(() => deliver(host, { jsonrpc: '2.0', id: 'zz', result: { content: [] } }, widget)).not.toThrow();
    await flush();
    expect(settled).toBe(false);

    transport.destroy();
    await pending;
  });

  it('onSend sees every send, respond and notify, and a throwing hook does not stop the post', async () => {
    const host = makeFakeWindow();
    const widget = makeFakeWindow();
    (globalThis as Record<string, unknown>).window = host;
    vi.spyOn(console, 'error').mockImplementation(() => undefined);

    const seen: Array<Record<string, unknown>> = [];
    const onSend = vi.fn((message: Record<string, unknown>) => {
      seen.push(message);
      throw new Error('hook failure');
    });
    const transport = new PostMessageTransport({ targetWindow: widget as unknown as Window, targetOrigin: '*', onSend });

    const request = transport.send('ui/initialize', {}).catch(() => undefined);
    transport.respond('r-1', { ok: true });
    transport.notify('ui/toolResult', { content: [] });

    expect(onSend).toHaveBeenCalledTimes(3);
    expect(widget.posted).toHaveLength(3);
    expect(seen).toEqual(widget.posted);

    transport.destroy();
    await request;
  });
});

// =============================================================================
// Sender authentication and document generations (reviews L93, L94)
// =============================================================================

describe('PostMessageTransport trust', () => {
  it('foreign source message is ignored', async () => {
    const host = makeFakeWindow();
    const widget = makeFakeWindow();
    const stranger = makeFakeWindow();
    (globalThis as Record<string, unknown>).window = host;

    const handler = vi.fn(async () => ({}));
    const notifications = vi.fn();
    const transport = new PostMessageTransport({ targetWindow: widget as unknown as Window, targetOrigin: '*' });
    transport.onRequest(handler);
    transport.onNotification(notifications);

    deliver(host, { jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'forged' } }, stranger);
    deliver(host, { jsonrpc: '2.0', method: 'ui/notifications/initialized', params: {} }, stranger);
    await flush();
    expect(handler).not.toHaveBeenCalled();
    expect(notifications).not.toHaveBeenCalled();
    expect(widget.posted).toHaveLength(0);
    expect(stranger.posted).toHaveLength(0);

    // Positive control: the same request from the target window is answered.
    deliver(host, { jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'real' } }, widget);
    await flush();
    expect(handler).toHaveBeenCalledTimes(1);
    expect(widget.posted).toHaveLength(1);
    expect(widget.posted[0].id).toBe(2);
    transport.destroy();
  });

  it('destroyed transport never answers an in-flight request', async () => {
    const host = makeFakeWindow();
    const widget = makeFakeWindow();
    (globalThis as Record<string, unknown>).window = host;

    let release: (value: unknown) => void = () => undefined;
    const slow = new Promise((resolve) => { release = resolve; });
    let failLater: (reason: Error) => void = () => undefined;
    const slowFailure = new Promise((_, reject) => { failLater = reject; });
    const onSend = vi.fn();
    const transport = new PostMessageTransport({ targetWindow: widget as unknown as Window, targetOrigin: '*', onSend });
    transport.onRequest((method) => (method === 'tools/call' ? slow : slowFailure));

    deliver(host, { jsonrpc: '2.0', id: 'in-flight', method: 'tools/call', params: {} }, widget);
    deliver(host, { jsonrpc: '2.0', id: 'in-flight-2', method: 'ui/message', params: {} }, widget);
    await flush();
    expect(widget.posted).toHaveLength(0);

    transport.destroy();
    release({ content: [{ type: 'text', text: 'late' }] });
    failLater(new Error('late failure'));
    await flush();
    await flush();

    expect(widget.posted).toHaveLength(0);
    expect(onSend).not.toHaveBeenCalled();
  });
});

// =============================================================================
// Server error text reaches the widget (gap 7)
// =============================================================================

describe('server error text', () => {
  it('firstTextOf skips non-text blocks', () => {
    expect(firstTextOf([{ type: 'image', data: 'x' }, { type: 'text', text: 'boom' }])).toBe('boom');
    expect(firstTextOf([{ type: 'text', text: 42 }, { type: 'text', text: 'second' }])).toBe('second');
  });

  it('firstTextOf handles empty and missing content', () => {
    expect(firstTextOf([])).toBeUndefined();
    expect(firstTextOf(undefined)).toBeUndefined();
    expect(firstTextOf('not an array')).toBeUndefined();
    expect(firstTextOf([null, { type: 'image', data: 'x' }])).toBeUndefined();
  });

  it('compat unwrap surfaces text behind an image block', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    installWidgetWithParent((message) => {
      if (message.method === 'tools/call') {
        return {
          jsonrpc: '2.0',
          id: message.id,
          result: {
            isError: true,
            content: [
              { type: 'image', data: 'x', mimeType: 'image/png' },
              { type: 'text', text: 'boom' },
            ],
          },
        };
      }
      return answerInitialize(message);
    });

    const app = new App({ name: 'fidelity', version: '1.0.0' });
    await app.connect();
    installCompat(app);
    const bridge = (globalThis as Record<string, any>).window.mcpBridge;
    await expect(bridge.callTool('shortlist', {})).resolves.toEqual({ success: false, error: 'boom' });
    app.destroy();
  });

  it('callServerTool returns the host error message as text content', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    installWidgetWithParent((message) => {
      if (message.method === 'tools/call') {
        return { jsonrpc: '2.0', id: message.id, error: { code: -32000, message: 'queue service unavailable' } };
      }
      return answerInitialize(message);
    });

    const app = new App({ name: 'fidelity', version: '1.0.0' });
    await app.connect();
    await expect(app.callServerTool({ name: 'shortlist', arguments: {} })).resolves.toEqual({
      content: [{ type: 'text', text: 'queue service unavailable' }],
      isError: true,
    });
    app.destroy();
  });

  it('callServerTool before connect returns a text naming the missing connection', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const app = new App({ name: 'fidelity', version: '1.0.0' });
    const result = await app.callServerTool({ name: 'shortlist' });
    expect(result.isError).toBe(true);
    expect(firstTextOf(result.content)).toMatch(/not connected/i);
  });
});

// =============================================================================
// ui/openLink opens web links only (D-11, WR-01, T-130-84)
// =============================================================================

describe('AppBridge ui/openLink', () => {
  const refused: unknown[] = [
    'javascript:alert(1)',
    'JAVASCRIPT:alert(1)',
    'data:text/html,x',
    'file:///etc/passwd',
    'blob:https://example.com/x',
    '/relative',
    '',
    42,
    undefined,
  ];

  it('externalLinkHref keeps http and https only', () => {
    expect(externalLinkHref('https://example.com/a?b=1')).toBe('https://example.com/a?b=1');
    expect(externalLinkHref('http://example.com')).toBe('http://example.com/');
    for (const url of refused) {
      expect(externalLinkHref(url), String(url)).toBeNull();
    }
  });

  it('opens only http and https URLs', async () => {
    const open = vi.fn();
    (globalThis as Record<string, unknown>).window = { location: { origin: 'null' }, open };
    const bridge = new AppBridge({
      iframe: { contentWindow: makeFakeWindow() } as unknown as HTMLIFrameElement,
      toolCallHandler: async () => ({ content: [] }),
    });
    const dispatch = (url: unknown) =>
      (bridge as unknown as {
        _handleRequest: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
      })._handleRequest('ui/openLink', { url });

    for (const url of refused) {
      await expect(dispatch(url), String(url)).rejects.toThrow(/only http and https/);
    }
    expect(open).not.toHaveBeenCalled();

    // Positive control: a web link is opened, once, with its normalized href.
    await expect(dispatch('https://example.com/a?b=1')).resolves.toEqual({});
    expect(open).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledWith('https://example.com/a?b=1', '_blank', 'noopener,noreferrer');
  });
});

// =============================================================================
// App.connect handshake (G-130-R4-01, 130-31)
// =============================================================================

describe('App.connect handshake', () => {
  it('App.connect sends ui/notifications/initialized after the initialize result', async () => {
    const { parent } = installWidgetWithParent(answerInitialize);
    const app = new App({ name: 'hs', version: '1.0.0' });
    await app.connect();
    await flush();

    const initialized = parent.posted.filter((m) => m.method === 'ui/notifications/initialized');
    expect(initialized).toHaveLength(1);
    expect(initialized[0]).toMatchObject({ jsonrpc: '2.0', method: 'ui/notifications/initialized' });
    expect(initialized[0].id).toBeUndefined();
    const initAt = parent.posted.findIndex((m) => m.method === 'ui/initialize');
    const initializedAt = parent.posted.indexOf(initialized[0]);
    expect(initAt).toBeGreaterThanOrEqual(0);
    expect(initializedAt).toBeGreaterThan(initAt);
  });

  it('App.connect sends no initialized when the host never answers', async () => {
    vi.useFakeTimers();
    try {
      const { parent } = installWidgetWithParent(() => undefined);
      const app = new App({ name: 'hs', version: '1.0.0' });
      const connecting = app.connect();
      // Fires the 2 s initialize timeout and drains the promise jobs it queues.
      await vi.advanceTimersByTimeAsync(2000);
      await connecting;

      expect(parent.posted.some((m) => m.method === 'ui/initialize')).toBe(true);
      expect(parent.posted.filter((m) => m.method === 'ui/notifications/initialized')).toHaveLength(0);
    } finally {
      vi.useRealTimers();
    }
  });
});

// =============================================================================
// Malformed tool results (G-130-R4-03, 130-34)
// =============================================================================

describe('App tool-result delivery', () => {
  it('App passes a non-object structuredContent to ontoolresult unchanged (no validation)', async () => {
    // Pins the preview's current behaviour: the bundled App does not validate
    // tool-result params. An ext-apps 1.7.5 App rejects this shape in its zod
    // schema and reports it through onerror instead (130-34-repro.txt).
    const { widget, parent } = installWidgetWithParent(answerInitialize);
    const app = new App({ name: 'malformed', version: '1.0.0' });
    const received: unknown[] = [];
    app.ontoolresult = (params) => {
      received.push(params);
    };
    await app.connect();
    await flush();

    const params = { structuredContent: 'oops' };
    deliver(widget, { jsonrpc: '2.0', method: 'ui/notifications/tool-result', params }, parent);
    await flush();

    expect(received).toHaveLength(1);
    expect(received[0]).toEqual({ structuredContent: 'oops' });
    expect(typeof (received[0] as { structuredContent: unknown }).structuredContent).toBe('string');
    app.destroy();
  });
});
