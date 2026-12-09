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
